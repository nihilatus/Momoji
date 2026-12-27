//! Strict explicit-only Ruby codec (`｜base《reading》`), canonical formatter,
//! markup stripper, and clipboard sanitizer.

use super::model::{InlineRun, RunStorage};
use super::{project_paragraph_with_mode, InlineProjectionMode};
use std::borrow::Cow;
use std::ops::Range;

const RUBY_BAR: char = '｜';
const RUBY_OPEN: char = '《';
const RUBY_CLOSE: char = '》';
const RUBY_MARKUP_DELIM_BYTES: usize =
    RUBY_BAR.len_utf8() + RUBY_OPEN.len_utf8() + RUBY_CLOSE.len_utf8();

/// Returns `true` if `s` contains any character disallowed inside a Ruby base
/// or reading (`\n`, `\r`, `｜`, `《`, `》`).
pub(crate) fn contains_ruby_forbidden_char(s: &str) -> bool {
    s.contains(['\n', '\r', RUBY_BAR, RUBY_OPEN, RUBY_CLOSE])
}

/// Zero-allocation streaming tracker mirroring [`parse_explicit_ruby`] to
/// count skipped Ruby delimiter and reading bytes inside one paragraph body.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RubySkipTracker {
    state: RubySkipState,
    hidden_bytes: usize,
    utf8_buf: [u8; 4],
    utf8_len: usize,
}

#[derive(Debug, Clone, Copy)]
enum RubySkipState {
    Plain,
    InBase {
        base_bytes: usize,
    },
    InReading {
        base_bytes: usize,
        reading_bytes: usize,
    },
}

impl RubySkipTracker {
    pub(crate) const fn new() -> Self {
        Self {
            state: RubySkipState::Plain,
            hidden_bytes: 0,
            utf8_buf: [0; 4],
            utf8_len: 0,
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::new();
    }

    pub(crate) fn feed_byte(&mut self, b: u8) {
        // Fast path: ASCII bytes outside a UTF-8 sequence cannot be `｜`/`《`/`》` (all 3-byte UTF-8).
        if self.utf8_len == 0 && b < 0x80 {
            if b == b'\n' || b == b'\r' {
                self.state = RubySkipState::Plain;
                return;
            }
            match self.state {
                RubySkipState::Plain => {}
                RubySkipState::InBase { base_bytes } => {
                    self.state = RubySkipState::InBase {
                        base_bytes: base_bytes + 1,
                    };
                }
                RubySkipState::InReading {
                    base_bytes,
                    reading_bytes,
                } => {
                    self.state = RubySkipState::InReading {
                        base_bytes,
                        reading_bytes: reading_bytes + 1,
                    };
                }
            }
            return;
        }
        if b < 0x80 || (b & 0xC0) == 0xC0 {
            self.utf8_len = 0;
        }
        if self.utf8_len < self.utf8_buf.len() {
            self.utf8_buf[self.utf8_len] = b;
            self.utf8_len += 1;
        }
        let expected = utf8_char_len(self.utf8_buf[0]);
        if self.utf8_len < expected {
            return;
        }
        let len = self.utf8_len;
        self.utf8_len = 0;
        let ch = std::str::from_utf8(&self.utf8_buf[..len])
            .ok()
            .and_then(|s| s.chars().next());
        let Some(ch) = ch else {
            return;
        };
        self.feed_char(ch, len);
    }

    fn feed_char(&mut self, ch: char, len: usize) {
        self.state = match self.state {
            RubySkipState::Plain => {
                if ch == RUBY_BAR {
                    RubySkipState::InBase { base_bytes: 0 }
                } else {
                    RubySkipState::Plain
                }
            }
            RubySkipState::InBase { base_bytes } => match ch {
                RUBY_BAR => RubySkipState::InBase { base_bytes: 0 },
                RUBY_OPEN => {
                    if base_bytes > 0 {
                        RubySkipState::InReading {
                            base_bytes,
                            reading_bytes: 0,
                        }
                    } else {
                        RubySkipState::Plain
                    }
                }
                RUBY_CLOSE | '\n' | '\r' => RubySkipState::Plain,
                _ => RubySkipState::InBase {
                    base_bytes: base_bytes + len,
                },
            },
            RubySkipState::InReading {
                base_bytes,
                reading_bytes,
            } => match ch {
                RUBY_CLOSE => {
                    if reading_bytes > 0 {
                        // Hidden bytes = `｜` + `《` + reading + `》`; base bytes stay visible.
                        self.hidden_bytes = self
                            .hidden_bytes
                            .saturating_add(RUBY_MARKUP_DELIM_BYTES + reading_bytes);
                    }
                    RubySkipState::Plain
                }
                RUBY_BAR => RubySkipState::InBase { base_bytes: 0 },
                RUBY_OPEN | '\n' | '\r' => RubySkipState::Plain,
                _ => RubySkipState::InReading {
                    base_bytes,
                    reading_bytes: reading_bytes + len,
                },
            },
        };
    }

    pub(crate) fn finish_para(&mut self, body_len: usize) -> usize {
        let hidden = self.hidden_bytes;
        self.reset();
        body_len.saturating_sub(hidden)
    }
}

fn utf8_char_len(first_byte: u8) -> usize {
    if first_byte < 0x80 {
        1
    } else if first_byte & 0xE0 == 0xC0 {
        2
    } else if first_byte & 0xF0 == 0xE0 {
        3
    } else if first_byte & 0xF8 == 0xF0 {
        4
    } else {
        1
    }
}

#[derive(Debug, Clone, Copy)]
enum ScanState {
    Plain,
    InBase {
        bar_pos: usize,
        base_start: usize,
    },
    InReading {
        bar_pos: usize,
        base_start: usize,
        base_end: usize,
        reading_start: usize,
    },
}

/// Parses strict explicit-only Ruby spans (`｜base《reading》`) in O(N) time
/// with zero heap allocation when no valid Ruby span is present.
pub(super) fn parse_explicit_ruby(raw: &str) -> RunStorage {
    if raw.is_empty() {
        return RunStorage::Empty;
    }
    // O(N) zero-alloc fast path when explicit markers cannot form a span.
    if !raw.contains(RUBY_BAR) || !raw.contains(RUBY_OPEN) {
        return RunStorage::Single(InlineRun::Plain {
            raw_range: 0..raw.len(),
        });
    }

    let mut state = ScanState::Plain;
    let mut plain_start = 0usize;
    let mut runs: Vec<InlineRun> = Vec::new();

    for (i, ch) in raw.char_indices() {
        state = match state {
            ScanState::Plain => {
                if ch == RUBY_BAR {
                    ScanState::InBase {
                        bar_pos: i,
                        base_start: i + RUBY_BAR.len_utf8(),
                    }
                } else {
                    ScanState::Plain
                }
            }
            ScanState::InBase {
                bar_pos,
                base_start,
            } => match ch {
                RUBY_BAR => ScanState::InBase {
                    bar_pos: i,
                    base_start: i + RUBY_BAR.len_utf8(),
                },
                RUBY_OPEN => {
                    if i > base_start {
                        ScanState::InReading {
                            bar_pos,
                            base_start,
                            base_end: i,
                            reading_start: i + RUBY_OPEN.len_utf8(),
                        }
                    } else {
                        ScanState::Plain
                    }
                }
                RUBY_CLOSE | '\n' | '\r' => ScanState::Plain,
                _ => ScanState::InBase {
                    bar_pos,
                    base_start,
                },
            },
            ScanState::InReading {
                bar_pos,
                base_start,
                base_end,
                reading_start,
            } => match ch {
                RUBY_CLOSE => {
                    if i > reading_start {
                        let raw_end = i + RUBY_CLOSE.len_utf8();
                        if plain_start < bar_pos {
                            runs.push(InlineRun::Plain {
                                raw_range: plain_start..bar_pos,
                            });
                        }
                        runs.push(InlineRun::Ruby {
                            raw_range: bar_pos..raw_end,
                            base_range: base_start..base_end,
                            ruby_range: reading_start..i,
                        });
                        plain_start = raw_end;
                    }
                    ScanState::Plain
                }
                RUBY_BAR => ScanState::InBase {
                    bar_pos: i,
                    base_start: i + RUBY_BAR.len_utf8(),
                },
                RUBY_OPEN | '\n' | '\r' => ScanState::Plain,
                _ => ScanState::InReading {
                    bar_pos,
                    base_start,
                    base_end,
                    reading_start,
                },
            },
        };
    }

    if runs.is_empty() {
        return RunStorage::Single(InlineRun::Plain {
            raw_range: 0..raw.len(),
        });
    }
    if plain_start < raw.len() {
        runs.push(InlineRun::Plain {
            raw_range: plain_start..raw.len(),
        });
    }
    if runs.len() == 1 {
        RunStorage::Single(runs.pop().expect("len == 1"))
    } else {
        RunStorage::Multiple(runs)
    }
}

/// Formats a canonical explicit Ruby span `｜{base}《{reading}》` iff both
/// `base` and `reading` are non-empty and contain no forbidden delimiter or
/// line-break characters.
pub fn format_ruby_span(base: &str, reading: &str) -> Option<String> {
    if base.is_empty()
        || reading.is_empty()
        || contains_ruby_forbidden_char(base)
        || contains_ruby_forbidden_char(reading)
    {
        return None;
    }
    Some(format!("{RUBY_BAR}{base}{RUBY_OPEN}{reading}{RUBY_CLOSE}"))
}

/// Returns the visible base text of `raw` under `mode`, borrowing zero-copy
/// when no Ruby spans are present.
pub fn strip_ruby_markup(raw: &str, mode: InlineProjectionMode) -> Cow<'_, str> {
    project_paragraph_with_mode(raw, mode).visible_base_text()
}

/// Extracts a clipboard-safe slice from `para_body[raw_range]` under `mode`:
/// complete Ruby spans wholly inside `raw_range` are preserved verbatim, while
/// partially overlapped Ruby spans drop broken delimiters and retain only the
/// selected base characters.
pub fn sanitize_clipboard_slice(
    para_body: &str,
    raw_range: Range<usize>,
    mode: InlineProjectionMode,
) -> String {
    let len = para_body.len();
    let s = raw_range.start.min(len);
    let e = raw_range.end.min(len).max(s);
    if s == e {
        return String::new();
    }
    let projected = project_paragraph_with_mode(para_body, mode);
    if projected.is_plain_identity() {
        return para_body[s..e].to_string();
    }
    let mut out = String::with_capacity(e - s);
    for run in projected.runs() {
        let r = run.raw_range();
        if r.end <= s || r.start >= e {
            continue;
        }
        match run {
            InlineRun::Plain { raw_range } => {
                out.push_str(&para_body[raw_range.start.max(s)..raw_range.end.min(e)]);
            }
            InlineRun::Ruby {
                raw_range: rr,
                base_range: b,
                ..
            } => {
                if rr.start >= s && rr.end <= e {
                    out.push_str(&para_body[rr.clone()]);
                } else {
                    let bs = b.start.max(s);
                    let be = b.end.min(e);
                    if bs < be {
                        out.push_str(&para_body[bs..be]);
                    }
                }
            }
        }
    }
    out
}
