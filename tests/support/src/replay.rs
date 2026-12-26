use crate::{replay_text, validate_relative_path};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

pub const VALID_PROVENANCES: &[&str] = &[
    "on-device capture",
    "derived_from_on_device_snapshot",
    "unknown_provenance",
    "synthetic",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    pub fn as_object(&self) -> Option<&[(String, JsonValue)]> {
        match self {
            Self::Object(fields) => Some(fields),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

pub fn obj_get<'a>(fields: &'a [(String, JsonValue)], key: &str) -> Option<&'a JsonValue> {
    fields.iter().find(|(k, _)| k == key).map(|(_, v)| v)
}

pub fn obj_req_str<'a>(fields: &'a [(String, JsonValue)], key: &str, ctx: &str) -> &'a str {
    obj_get(fields, key)
        .and_then(JsonValue::as_str)
        .unwrap_or_else(|| panic!("missing or non-string field {key:?} in {ctx}"))
}

pub fn obj_opt_str<'a>(fields: &'a [(String, JsonValue)], key: &str, ctx: &str) -> Option<&'a str> {
    match obj_get(fields, key) {
        None | Some(JsonValue::Null) => None,
        Some(v) => Some(
            v.as_str()
                .unwrap_or_else(|| panic!("field {key:?} must be string in {ctx}")),
        ),
    }
}

pub fn obj_req_i64(fields: &[(String, JsonValue)], key: &str, ctx: &str) -> i64 {
    obj_get(fields, key)
        .and_then(JsonValue::as_i64)
        .unwrap_or_else(|| panic!("missing or non-integer field {key:?} in {ctx}"))
}

pub fn obj_opt_i64(fields: &[(String, JsonValue)], key: &str, ctx: &str) -> Option<i64> {
    match obj_get(fields, key) {
        None | Some(JsonValue::Null) => None,
        Some(v) => Some(
            v.as_i64()
                .unwrap_or_else(|| panic!("field {key:?} must be integer in {ctx}")),
        ),
    }
}

pub fn obj_opt_bool(fields: &[(String, JsonValue)], key: &str, ctx: &str) -> Option<bool> {
    match obj_get(fields, key) {
        None | Some(JsonValue::Null) => None,
        Some(v) => Some(
            v.as_bool()
                .unwrap_or_else(|| panic!("field {key:?} must be boolean in {ctx}")),
        ),
    }
}

pub fn obj_opt_str_list(fields: &[(String, JsonValue)], key: &str, ctx: &str) -> Vec<String> {
    match obj_get(fields, key) {
        None | Some(JsonValue::Null) => Vec::new(),
        Some(JsonValue::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .unwrap_or_else(|| panic!("array {key:?} must contain strings in {ctx}"))
                    .to_string()
            })
            .collect(),
        Some(_) => panic!("field {key:?} must be string array in {ctx}"),
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            bytes: input.as_bytes(),
            pos: 0,
        }
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b' ' | b'\t') {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), String> {
        match self.peek() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            Some(b) => Err(format!(
                "expected {:?} at byte {}, found {:?}",
                expected as char, self.pos, b as char
            )),
            None => Err(format!(
                "expected {:?} at byte {}, found EOF",
                expected as char, self.pos
            )),
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'"') => Ok(JsonValue::Str(self.parse_string()?)),
            Some(b'{') => Ok(JsonValue::Object(self.parse_object()?)),
            Some(b'[') => Ok(JsonValue::Array(self.parse_array()?)),
            Some(b't') => {
                self.consume_literal(b"true")?;
                Ok(JsonValue::Bool(true))
            }
            Some(b'f') => {
                self.consume_literal(b"false")?;
                Ok(JsonValue::Bool(false))
            }
            Some(b'n') => {
                self.consume_literal(b"null")?;
                Ok(JsonValue::Null)
            }
            Some(b'-') | Some(b'0'..=b'9') => Ok(JsonValue::Int(self.parse_int()?)),
            Some(b) => Err(format!(
                "unexpected byte {:?} at byte {}",
                b as char, self.pos
            )),
            None => Err("unexpected EOF".to_string()),
        }
    }

    fn consume_literal(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.bytes[self.pos..].starts_with(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(format!("invalid literal at byte {}", self.pos))
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        if self.pos + 4 > self.bytes.len() {
            return Err(format!("truncated \\u escape at byte {}", self.pos));
        }
        let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
            .map_err(|_| format!("non-UTF8 \\u escape at byte {}", self.pos))?;
        let val = u16::from_str_radix(hex, 16)
            .map_err(|_| format!("invalid \\u{hex} escape at byte {}", self.pos))?;
        self.pos += 4;
        Ok(val)
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = self
                    .bytes
                    .get(self.pos)
                    .copied()
                    .ok_or_else(|| "unterminated escape sequence".to_string())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if !self.bytes[self.pos..].starts_with(b"\\u") {
                                return Err(format!(
                                    "missing low surrogate after \\u{code:04X} at byte {}",
                                    self.pos
                                ));
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err(format!(
                                    "invalid low surrogate \\u{low:04X} at byte {}",
                                    self.pos
                                ));
                            }
                            let combined =
                                0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                            let ch = char::from_u32(combined)
                                .ok_or_else(|| format!("invalid Unicode scalar U+{combined:X}"))?;
                            out.push(ch);
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            return Err(format!("unpaired low surrogate \\u{code:04X}"));
                        } else {
                            let ch = char::from_u32(code as u32)
                                .ok_or_else(|| format!("invalid Unicode scalar \\u{code:04X}"))?;
                            out.push(ch);
                        }
                    }
                    other => {
                        return Err(format!(
                            "unsupported escape \\{} at byte {}",
                            other as char,
                            self.pos - 1
                        ))
                    }
                }
            } else if b < 0x20 {
                return Err(format!(
                    "unescaped control byte 0x{b:02X} in string at byte {}",
                    self.pos
                ));
            } else if b < 0x80 {
                out.push(b as char);
                self.pos += 1;
            } else {
                let tail = std::str::from_utf8(&self.bytes[self.pos..])
                    .map_err(|_| format!("invalid UTF-8 at byte {}", self.pos))?;
                let ch = tail.chars().next().unwrap();
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err("unterminated JSON string".to_string())
    }

    fn parse_int(&mut self) -> Result<i64, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let digits_start = self.pos;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        if self.pos == digits_start {
            return Err(format!("invalid integer at byte {start}"));
        }
        if matches!(self.peek(), Some(b'.') | Some(b'e') | Some(b'E')) {
            return Err(format!(
                "floating-point numbers are not supported at byte {start}"
            ));
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "non-UTF8 integer".to_string())?;
        s.parse::<i64>()
            .map_err(|err| format!("integer out of range {s:?}: {err}"))
    }

    fn parse_array(&mut self) -> Result<Vec<JsonValue>, String> {
        self.expect_byte(b'[')?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(items);
        }
        loop {
            items.push(self.parse_value()?);
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(items);
                }
                other => {
                    return Err(format!(
                        "expected ',' or ']' in array at byte {}, got {:?}",
                        self.pos,
                        other.map(|b| b as char)
                    ))
                }
            }
        }
    }

    fn parse_object(&mut self) -> Result<Vec<(String, JsonValue)>, String> {
        self.expect_byte(b'{')?;
        let mut fields: Vec<(String, JsonValue)> = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(fields);
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            if fields.iter().any(|(existing, _)| existing == &key) {
                return Err(format!("duplicate JSON key {key:?}"));
            }
            self.skip_ws();
            self.expect_byte(b':')?;
            let val = self.parse_value()?;
            fields.push((key, val));
            self.skip_ws();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(fields);
                }
                other => {
                    return Err(format!(
                        "expected ',' or '}}' in object at byte {}, got {:?}",
                        self.pos,
                        other.map(|b| b as char)
                    ))
                }
            }
        }
    }
}

pub fn parse_json_object_line(line: &str) -> Result<Vec<(String, JsonValue)>, String> {
    let mut parser = JsonParser::new(line);
    let obj = parser.parse_object()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(format!(
            "trailing characters after JSON object at byte {}",
            parser.pos
        ));
    }
    Ok(obj)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtMockDeviceSpec {
    pub mac: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
    pub is_hid_candidate: bool,
    pub is_keyboard_hint: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtMockUhidNodeSpec {
    pub name: String,
    pub uniq: Option<String>,
    pub phys: Option<String>,
    pub sysfs_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayStep {
    pub seq: u64,
    pub op: ReplayOp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayOp {
    SeedFile {
        rel_path: String,
        content: String,
    },
    BtMockInit {
        powered: bool,
        status_text: String,
        devices: Vec<BtMockDeviceSpec>,
        uhid_nodes: Vec<BtMockUhidNodeSpec>,
    },
    KeyboardLifecycle {
        active_name: Option<String>,
        lifecycle: String,
    },
    RenderInitial,
    TypeAscii {
        text: String,
    },
    PressKey {
        key: String,
        shift: bool,
        ctrl: bool,
        alt: bool,
    },
    CycleCandidateUntil {
        surface: String,
        max_steps: usize,
    },
    AdvanceTime {
        ms: u64,
    },
    TickAndRender,
    DrainDrawCalls,
    TapMenuTrigger,
    TapMenuAction {
        action: String,
        arg_str: Option<String>,
        arg_int: Option<i64>,
        arg_bool: Option<bool>,
    },
    TapCandidateSlot {
        index: usize,
    },
    TapRecoveryAccept,
    InitPairingRecorder,
    ShowPairingPrompt {
        fixture: String,
        kind: String,
    },
    TapPairingConfirm,
    SetHwCharging {
        is_charging: bool,
    },
    DrainBtUntilDevices {
        expected_len: usize,
        timeout_ms: u64,
    },
    RenderSleep,
    RenderStatus {
        message: String,
    },
    SnapshotText {
        name: String,
    },
    AssertState {
        check: String,
        expected_str: Option<String>,
    },
    Checkpoint {
        id: String,
        title: String,
        note: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointManifestEntry {
    pub checkpoint_id: String,
    pub scenario: String,
    pub frame_index: usize,
    pub provenance: String,
    pub source_ref: String,
    pub expect_orientation: Option<String>,
    pub expect_direction: Option<String>,
    pub expect_ime_phase: Option<String>,
    pub expect_text_contains: Vec<String>,
    pub expect_inline_contains: Vec<String>,
    pub expect_note_contains: Option<String>,
    pub expect_note_present: Option<bool>,
    pub expect_candidate_bar_visible: Option<bool>,
    pub expect_candidate_slots_min: Option<usize>,
    pub expect_selected_candidate: Option<String>,
    pub expect_menu_open: Option<bool>,
    pub expect_active_tab: Option<String>,
    pub expect_phantom_gap: Option<bool>,
    pub expect_doc_dirty: Option<bool>,
    pub expect_draft_focus_mode: Option<bool>,
    pub expect_font_family: Option<String>,
    pub expect_font_weight: Option<i8>,
    pub expect_brightness: Option<u8>,
    pub expect_warmth: Option<u8>,
    pub expect_draft_count_min: Option<usize>,
    pub expect_exit_confirm_armed: Option<bool>,
    pub expect_exit_requested: Option<bool>,
    pub expect_exit_reason: Option<String>,
    pub expect_pairing_confirmed: Option<bool>,
    pub expect_draw_count: Option<usize>,
    pub expect_draw_count_min: Option<usize>,
    pub expect_waveform: Option<String>,
    pub expect_flashing: Option<bool>,
    pub expect_native_full_rect: Option<bool>,
    pub expect_wait_calls_min: Option<usize>,
    pub expect_editor_overlay: Option<String>,
    pub expect_ime_target: Option<String>,
    pub expect_furigana_base: Option<String>,
    pub expect_furigana_card_above_candidate_bar: Option<bool>,
    pub expect_lexicon_word: Option<String>,
    pub expect_lexicon_read_only: Option<bool>,
    pub expect_lexicon_definitions_min: Option<usize>,
    pub expect_lexicon_candidates_min: Option<usize>,
    pub expect_split_diff_active: Option<bool>,
    pub expect_active_doc_read_only: Option<bool>,
    pub requires_real_assets_for_ink: bool,
}

fn parse_bt_devices(fields: &[(String, JsonValue)], ctx: &str) -> Vec<BtMockDeviceSpec> {
    let Some(val) = obj_get(fields, "devices") else {
        return Vec::new();
    };
    let arr = val
        .as_array()
        .unwrap_or_else(|| panic!("devices must be array in {ctx}"));
    arr.iter()
        .enumerate()
        .map(|(i, item)| {
            let obj = item
                .as_object()
                .unwrap_or_else(|| panic!("device[{i}] must be object in {ctx}"));
            let dctx = format!("{ctx} device[{i}]");
            BtMockDeviceSpec {
                mac: obj_req_str(obj, "mac", &dctx).to_string(),
                name: obj_req_str(obj, "name", &dctx).to_string(),
                paired: obj_opt_bool(obj, "paired", &dctx).unwrap_or(false),
                connected: obj_opt_bool(obj, "connected", &dctx).unwrap_or(false),
                is_hid_candidate: obj_opt_bool(obj, "is_hid_candidate", &dctx).unwrap_or(false),
                is_keyboard_hint: obj_opt_bool(obj, "is_keyboard_hint", &dctx).unwrap_or(false),
            }
        })
        .collect()
}

fn parse_bt_uhid_nodes(fields: &[(String, JsonValue)], ctx: &str) -> Vec<BtMockUhidNodeSpec> {
    let Some(val) = obj_get(fields, "uhid_nodes") else {
        return Vec::new();
    };
    let arr = val
        .as_array()
        .unwrap_or_else(|| panic!("uhid_nodes must be array in {ctx}"));
    arr.iter()
        .enumerate()
        .map(|(i, item)| {
            let obj = item
                .as_object()
                .unwrap_or_else(|| panic!("uhid_node[{i}] must be object in {ctx}"));
            let nctx = format!("{ctx} uhid_node[{i}]");
            BtMockUhidNodeSpec {
                name: obj_req_str(obj, "name", &nctx).to_string(),
                uniq: obj_opt_str(obj, "uniq", &nctx).map(str::to_string),
                phys: obj_opt_str(obj, "phys", &nctx).map(str::to_string),
                sysfs_path: obj_req_str(obj, "sysfs_path", &nctx).to_string(),
            }
        })
        .collect()
}

pub fn load_replay_steps(relative_path: &str) -> Vec<ReplayStep> {
    let text = replay_text(relative_path);
    assert!(
        !text.contains('\r'),
        "replay file {relative_path:?} must use LF line endings"
    );
    let mut steps = Vec::new();
    let mut prev_seq: Option<u64> = None;

    for (line_idx, raw_line) in text.lines().enumerate() {
        if raw_line.trim().is_empty() {
            continue;
        }
        let ctx = format!("{relative_path}:{}", line_idx + 1);
        let obj = parse_json_object_line(raw_line)
            .unwrap_or_else(|err| panic!("invalid JSONL in {ctx}: {err}"));

        let seq_raw = obj_req_i64(&obj, "seq", &ctx);
        let seq = u64::try_from(seq_raw)
            .unwrap_or_else(|_| panic!("seq must be non-negative in {ctx}: {seq_raw}"));
        if let Some(prev) = prev_seq {
            assert!(
                seq > prev,
                "seq must be strictly increasing in {ctx}: {seq} <= {prev}"
            );
        }
        prev_seq = Some(seq);

        let op_name = obj_req_str(&obj, "op", &ctx);
        let op = match op_name {
            "seed_file" => {
                let rel_path = obj_req_str(&obj, "rel_path", &ctx);
                let _ = validate_relative_path(rel_path);
                ReplayOp::SeedFile {
                    rel_path: rel_path.to_string(),
                    content: obj_req_str(&obj, "content", &ctx).to_string(),
                }
            }
            "bt_mock_init" => ReplayOp::BtMockInit {
                powered: obj_opt_bool(&obj, "powered", &ctx).unwrap_or(true),
                status_text: obj_req_str(&obj, "status_text", &ctx).to_string(),
                devices: parse_bt_devices(&obj, &ctx),
                uhid_nodes: parse_bt_uhid_nodes(&obj, &ctx),
            },
            "keyboard_lifecycle" => ReplayOp::KeyboardLifecycle {
                active_name: obj_opt_str(&obj, "active_name", &ctx).map(str::to_string),
                lifecycle: obj_req_str(&obj, "lifecycle", &ctx).to_string(),
            },
            "render_initial" => ReplayOp::RenderInitial,
            "type_ascii" => ReplayOp::TypeAscii {
                text: obj_req_str(&obj, "text", &ctx).to_string(),
            },
            "press_key" => ReplayOp::PressKey {
                key: obj_req_str(&obj, "key", &ctx).to_string(),
                shift: obj_opt_bool(&obj, "shift", &ctx).unwrap_or(false),
                ctrl: obj_opt_bool(&obj, "ctrl", &ctx).unwrap_or(false),
                alt: obj_opt_bool(&obj, "alt", &ctx).unwrap_or(false),
            },
            "cycle_candidate_until" => {
                let max_raw = obj_opt_i64(&obj, "max_steps", &ctx).unwrap_or(32);
                let max_steps = usize::try_from(max_raw).unwrap_or_else(|_| {
                    panic!("invalid max_steps {max_raw} in {ctx}");
                });
                assert!(max_steps > 0, "max_steps must be > 0 in {ctx}");
                ReplayOp::CycleCandidateUntil {
                    surface: obj_req_str(&obj, "surface", &ctx).to_string(),
                    max_steps,
                }
            }
            "advance_time" => {
                let ms_raw = obj_req_i64(&obj, "ms", &ctx);
                let ms = u64::try_from(ms_raw)
                    .unwrap_or_else(|_| panic!("invalid ms {ms_raw} in {ctx}"));
                ReplayOp::AdvanceTime { ms }
            }
            "tick_and_render" => ReplayOp::TickAndRender,
            "drain_draw_calls" => ReplayOp::DrainDrawCalls,
            "tap_menu_trigger" => ReplayOp::TapMenuTrigger,
            "tap_menu_action" => ReplayOp::TapMenuAction {
                action: obj_req_str(&obj, "action", &ctx).to_string(),
                arg_str: obj_opt_str(&obj, "arg_str", &ctx).map(str::to_string),
                arg_int: obj_opt_i64(&obj, "arg_int", &ctx),
                arg_bool: obj_opt_bool(&obj, "arg_bool", &ctx),
            },
            "tap_candidate_slot" => {
                let idx_raw = obj_req_i64(&obj, "index", &ctx);
                let index = usize::try_from(idx_raw)
                    .unwrap_or_else(|_| panic!("invalid candidate slot index {idx_raw} in {ctx}"));
                ReplayOp::TapCandidateSlot { index }
            }
            "tap_recovery_accept" => ReplayOp::TapRecoveryAccept,
            "init_pairing_recorder" => ReplayOp::InitPairingRecorder,
            "show_pairing_prompt" => ReplayOp::ShowPairingPrompt {
                fixture: obj_req_str(&obj, "fixture", &ctx).to_string(),
                kind: obj_req_str(&obj, "kind", &ctx).to_string(),
            },
            "tap_pairing_confirm" => ReplayOp::TapPairingConfirm,
            "set_hw_charging" => ReplayOp::SetHwCharging {
                is_charging: obj_opt_bool(&obj, "is_charging", &ctx).unwrap_or(true),
            },
            "drain_bt_until_devices" => {
                let expected_len = usize::try_from(obj_req_i64(&obj, "expected_len", &ctx))
                    .unwrap_or_else(|_| panic!("invalid expected_len in {ctx}"));
                let timeout_ms =
                    u64::try_from(obj_opt_i64(&obj, "timeout_ms", &ctx).unwrap_or(2000))
                        .unwrap_or_else(|_| panic!("invalid timeout_ms in {ctx}"));
                ReplayOp::DrainBtUntilDevices {
                    expected_len,
                    timeout_ms,
                }
            }
            "render_sleep" => ReplayOp::RenderSleep,
            "render_status" => ReplayOp::RenderStatus {
                message: obj_req_str(&obj, "message", &ctx).to_string(),
            },
            "snapshot_text" => ReplayOp::SnapshotText {
                name: obj_req_str(&obj, "name", &ctx).to_string(),
            },
            "assert_state" => ReplayOp::AssertState {
                check: obj_req_str(&obj, "check", &ctx).to_string(),
                expected_str: obj_opt_str(&obj, "expected_str", &ctx).map(str::to_string),
            },
            "checkpoint" => ReplayOp::Checkpoint {
                id: obj_req_str(&obj, "id", &ctx).to_string(),
                title: obj_req_str(&obj, "title", &ctx).to_string(),
                note: obj_opt_str(&obj, "note", &ctx).unwrap_or("").to_string(),
            },
            other => panic!("unknown replay op {other:?} in {ctx}"),
        };

        steps.push(ReplayStep { seq, op });
    }

    assert!(
        !steps.is_empty(),
        "replay file {relative_path:?} produced zero steps"
    );
    steps
}

fn opt_usize(fields: &[(String, JsonValue)], key: &str, ctx: &str) -> Option<usize> {
    obj_opt_i64(fields, key, ctx)
        .map(|v| usize::try_from(v).unwrap_or_else(|_| panic!("invalid usize {key}={v} in {ctx}")))
}

fn opt_u8(fields: &[(String, JsonValue)], key: &str, ctx: &str) -> Option<u8> {
    obj_opt_i64(fields, key, ctx)
        .map(|v| u8::try_from(v).unwrap_or_else(|_| panic!("invalid u8 {key}={v} in {ctx}")))
}

fn opt_i8(fields: &[(String, JsonValue)], key: &str, ctx: &str) -> Option<i8> {
    obj_opt_i64(fields, key, ctx)
        .map(|v| i8::try_from(v).unwrap_or_else(|_| panic!("invalid i8 {key}={v} in {ctx}")))
}

pub fn load_checkpoint_manifest(relative_path: &str) -> Vec<CheckpointManifestEntry> {
    let text = replay_text(relative_path);
    assert!(
        !text.contains('\r'),
        "checkpoint manifest {relative_path:?} must use LF line endings"
    );

    let mut entries = Vec::new();
    let mut seen_ids = HashSet::new();

    for (line_idx, raw_line) in text.lines().enumerate() {
        if raw_line.trim().is_empty() {
            continue;
        }
        let ctx = format!("{relative_path}:{}", line_idx + 1);
        let obj = parse_json_object_line(raw_line)
            .unwrap_or_else(|err| panic!("invalid JSONL in {ctx}: {err}"));

        let checkpoint_id = obj_req_str(&obj, "checkpoint_id", &ctx).to_string();
        assert!(
            seen_ids.insert(checkpoint_id.clone()),
            "duplicate checkpoint_id {checkpoint_id:?} in {ctx}"
        );

        let scenario = obj_req_str(&obj, "scenario", &ctx).to_string();
        let frame_raw = obj_req_i64(&obj, "frame_index", &ctx);
        let frame_index = usize::try_from(frame_raw)
            .ok()
            .filter(|&n| n >= 1)
            .unwrap_or_else(|| panic!("invalid frame_index {frame_raw} in {ctx}"));

        let provenance = obj_req_str(&obj, "provenance", &ctx).to_string();
        assert!(
            VALID_PROVENANCES.contains(&provenance.as_str()),
            "invalid provenance {provenance:?} in {ctx}"
        );

        let source_ref = obj_req_str(&obj, "source_ref", &ctx).to_string();
        assert!(!source_ref.trim().is_empty(), "empty source_ref in {ctx}");

        entries.push(CheckpointManifestEntry {
            checkpoint_id,
            scenario,
            frame_index,
            provenance,
            source_ref,
            expect_orientation: obj_opt_str(&obj, "expect_orientation", &ctx).map(str::to_string),
            expect_direction: obj_opt_str(&obj, "expect_direction", &ctx).map(str::to_string),
            expect_ime_phase: obj_opt_str(&obj, "expect_ime_phase", &ctx).map(str::to_string),
            expect_text_contains: obj_opt_str_list(&obj, "expect_text_contains", &ctx),
            expect_inline_contains: obj_opt_str_list(&obj, "expect_inline_contains", &ctx),
            expect_note_contains: obj_opt_str(&obj, "expect_note_contains", &ctx)
                .map(str::to_string),
            expect_note_present: obj_opt_bool(&obj, "expect_note_present", &ctx),
            expect_candidate_bar_visible: obj_opt_bool(&obj, "expect_candidate_bar_visible", &ctx),
            expect_candidate_slots_min: opt_usize(&obj, "expect_candidate_slots_min", &ctx),
            expect_selected_candidate: obj_opt_str(&obj, "expect_selected_candidate", &ctx)
                .map(str::to_string),
            expect_menu_open: obj_opt_bool(&obj, "expect_menu_open", &ctx),
            expect_active_tab: obj_opt_str(&obj, "expect_active_tab", &ctx).map(str::to_string),
            expect_phantom_gap: obj_opt_bool(&obj, "expect_phantom_gap", &ctx),
            expect_doc_dirty: obj_opt_bool(&obj, "expect_doc_dirty", &ctx),
            expect_draft_focus_mode: obj_opt_bool(&obj, "expect_draft_focus_mode", &ctx),
            expect_font_family: obj_opt_str(&obj, "expect_font_family", &ctx).map(str::to_string),
            expect_font_weight: opt_i8(&obj, "expect_font_weight", &ctx),
            expect_brightness: opt_u8(&obj, "expect_brightness", &ctx),
            expect_warmth: opt_u8(&obj, "expect_warmth", &ctx),
            expect_draft_count_min: opt_usize(&obj, "expect_draft_count_min", &ctx),
            expect_exit_confirm_armed: obj_opt_bool(&obj, "expect_exit_confirm_armed", &ctx),
            expect_exit_requested: obj_opt_bool(&obj, "expect_exit_requested", &ctx),
            expect_exit_reason: obj_opt_str(&obj, "expect_exit_reason", &ctx).map(str::to_string),
            expect_pairing_confirmed: obj_opt_bool(&obj, "expect_pairing_confirmed", &ctx),
            expect_draw_count: opt_usize(&obj, "expect_draw_count", &ctx),
            expect_draw_count_min: opt_usize(&obj, "expect_draw_count_min", &ctx),
            expect_waveform: obj_opt_str(&obj, "expect_waveform", &ctx).map(str::to_string),
            expect_flashing: obj_opt_bool(&obj, "expect_flashing", &ctx),
            expect_native_full_rect: obj_opt_bool(&obj, "expect_native_full_rect", &ctx),
            expect_wait_calls_min: opt_usize(&obj, "expect_wait_calls_min", &ctx),
            expect_editor_overlay: obj_opt_str(&obj, "expect_editor_overlay", &ctx)
                .map(str::to_string),
            expect_ime_target: obj_opt_str(&obj, "expect_ime_target", &ctx).map(str::to_string),
            expect_furigana_base: obj_opt_str(&obj, "expect_furigana_base", &ctx)
                .map(str::to_string),
            expect_furigana_card_above_candidate_bar: obj_opt_bool(
                &obj,
                "expect_furigana_card_above_candidate_bar",
                &ctx,
            ),
            expect_lexicon_word: obj_opt_str(&obj, "expect_lexicon_word", &ctx).map(str::to_string),
            expect_lexicon_read_only: obj_opt_bool(&obj, "expect_lexicon_read_only", &ctx),
            expect_lexicon_definitions_min: opt_usize(&obj, "expect_lexicon_definitions_min", &ctx),
            expect_lexicon_candidates_min: opt_usize(&obj, "expect_lexicon_candidates_min", &ctx),
            expect_split_diff_active: obj_opt_bool(&obj, "expect_split_diff_active", &ctx),
            expect_active_doc_read_only: obj_opt_bool(&obj, "expect_active_doc_read_only", &ctx),
            requires_real_assets_for_ink: obj_opt_bool(&obj, "requires_real_assets_for_ink", &ctx)
                .unwrap_or(false),
        });
    }

    entries
}

pub fn is_fat32_cross_os_safe_filename(name: &str) -> bool {
    if name.is_empty() || name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    if name.chars().any(|c| {
        matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) < 0x20
    }) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    !matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Verifies FAT32 / cross-OS filename and text-encoding hygiene under
/// `root` (safe names, LF-only text, no symlinks). This is about files
/// copied to the Kobo FAT32 `/mnt/onboard`, not about supported build
/// hosts — all hosts are Linux.
pub fn verify_directory_fat32_cross_os_hygiene(root: &Path) {
    fn walk(dir: &Path, count: &mut usize) {
        let entries = fs::read_dir(dir)
            .unwrap_or_else(|err| panic!("failed to read dir {}: {err}", dir.display()));
        for entry in entries {
            let entry = entry.unwrap_or_else(|err| {
                panic!("failed to read dir entry in {}: {err}", dir.display())
            });
            let file_name_os = entry.file_name();
            let file_name = file_name_os.to_str().unwrap_or_else(|| {
                panic!("non-UTF8 filename in {}", dir.display());
            });
            assert!(
                is_fat32_cross_os_safe_filename(file_name),
                "FAT32/cross-OS-unsafe filename {:?} under {}",
                file_name,
                dir.display()
            );
            let path = entry.path();
            let meta = fs::symlink_metadata(&path)
                .unwrap_or_else(|err| panic!("failed to stat {}: {err}", path.display()));
            assert!(
                !meta.file_type().is_symlink(),
                "symlinks are forbidden under {}: {}",
                dir.display(),
                path.display()
            );
            if meta.is_dir() {
                walk(&path, count);
            } else {
                *count += 1;
                let bytes = fs::read(&path)
                    .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
                assert!(
                    std::str::from_utf8(&bytes).is_ok(),
                    "non-UTF8 file under {}: {}",
                    dir.display(),
                    path.display()
                );
                assert!(
                    !bytes.contains(&b'\r'),
                    "CR/CRLF line ending found in {}",
                    path.display()
                );
            }
        }
    }

    let mut file_count = 0usize;
    walk(root, &mut file_count);
    assert!(
        file_count > 0,
        "expected at least one file under {}",
        root.display()
    );
}
