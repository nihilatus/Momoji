use super::{fnv1a64, fnv1a64_hi, para_hash_monoid, DocHash, HashMonoid};
use std::io;

pub(crate) fn invalid_utf8_error() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid UTF-8 in draft")
}

/// Streaming UTF-8 validation + line-ending normalization in O(chunk)
/// memory. Yields the normalized byte stream (`\r\n` and lone `\r`
/// become `\n`); illegal UTF-8 or a truncated trailing sequence is
/// reported as [`io::ErrorKind::InvalidData`]. This is the single
/// implementation shared by paragraph streaming, file comparison,
/// and UTF-8 validation.
pub(crate) struct NormalizedUtf8Stream<R: io::Read> {
    reader: R,
    read_buf: Vec<u8>,
    out_buf: Vec<u8>,
    out_pos: usize,
    carry: Vec<u8>,
    skip_leading_lf: bool,
    underlying_eof: bool,
}

impl<R: io::Read> NormalizedUtf8Stream<R> {
    pub(crate) fn new(reader: R) -> Self {
        Self::with_buf_capacity(reader, 64 * 1024)
    }

    pub(crate) fn with_buf_capacity(reader: R, capacity: usize) -> Self {
        Self {
            reader,
            read_buf: vec![0u8; capacity.max(1)],
            out_buf: Vec::new(),
            out_pos: 0,
            carry: Vec::new(),
            skip_leading_lf: false,
            underlying_eof: false,
        }
    }

    // Split-field form so callers can borrow `read_buf`/`combined`
    // immutably while normalizing into `out_buf` without copying the
    // segment into a temporary Vec first.
    fn normalize_segment_into(
        out_buf: &mut Vec<u8>,
        out_pos: &mut usize,
        skip_leading_lf: &mut bool,
        segment: &[u8],
    ) {
        out_buf.clear();
        *out_pos = 0;
        // Fast path for the overwhelmingly common pure-LF chunk: copy
        // the validated segment wholesale instead of scanning per byte.
        if !*skip_leading_lf && !segment.contains(&b'\r') {
            out_buf.extend_from_slice(segment);
            return;
        }
        for &byte in segment {
            if *skip_leading_lf {
                *skip_leading_lf = false;
                if byte == b'\n' {
                    continue;
                }
            }
            if byte == b'\r' {
                out_buf.push(b'\n');
                *skip_leading_lf = true;
            } else {
                out_buf.push(byte);
            }
        }
    }

    /// Refills `out_buf`; returns `false` only at true end-of-stream.
    /// A chunk that normalizes to nothing (e.g. a lone skipped `\n`, or
    /// bytes that are only the start of a multi-byte sequence) keeps the
    /// loop reading instead of being mistaken for EOF.
    fn fill(&mut self) -> io::Result<bool> {
        loop {
            if self.out_pos < self.out_buf.len() {
                return Ok(true);
            }
            if self.underlying_eof {
                return Ok(false);
            }
            let n = match self.reader.read(&mut self.read_buf) {
                Ok(n) => n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) => return Err(err),
            };
            if n == 0 {
                if !self.carry.is_empty() {
                    return Err(invalid_utf8_error());
                }
                self.underlying_eof = true;
                return Ok(false);
            }
            if self.carry.is_empty() {
                match std::str::from_utf8(&self.read_buf[..n]) {
                    Ok(_) => {
                        Self::normalize_segment_into(
                            &mut self.out_buf,
                            &mut self.out_pos,
                            &mut self.skip_leading_lf,
                            &self.read_buf[..n],
                        );
                    }
                    Err(err) => {
                        if err.error_len().is_some() {
                            return Err(invalid_utf8_error());
                        }
                        let valid_up_to = err.valid_up_to();
                        self.carry.extend_from_slice(&self.read_buf[valid_up_to..n]);
                        Self::normalize_segment_into(
                            &mut self.out_buf,
                            &mut self.out_pos,
                            &mut self.skip_leading_lf,
                            &self.read_buf[..valid_up_to],
                        );
                    }
                }
            } else {
                let mut combined = Vec::with_capacity(self.carry.len() + n);
                combined.extend_from_slice(&self.carry);
                self.carry.clear();
                combined.extend_from_slice(&self.read_buf[..n]);
                match std::str::from_utf8(&combined) {
                    Ok(_) => Self::normalize_segment_into(
                        &mut self.out_buf,
                        &mut self.out_pos,
                        &mut self.skip_leading_lf,
                        &combined,
                    ),
                    Err(err) => {
                        if err.error_len().is_some() {
                            return Err(invalid_utf8_error());
                        }
                        let valid_up_to = err.valid_up_to();
                        let mut remainder = [0u8; 4];
                        let remainder_len = combined.len() - valid_up_to;
                        remainder[..remainder_len].copy_from_slice(&combined[valid_up_to..]);
                        Self::normalize_segment_into(
                            &mut self.out_buf,
                            &mut self.out_pos,
                            &mut self.skip_leading_lf,
                            &combined[..valid_up_to],
                        );
                        self.carry.extend_from_slice(&remainder[..remainder_len]);
                    }
                }
            }
            if !self.out_buf.is_empty() {
                return Ok(true);
            }
            // Normalized to nothing (skipped LF / incomplete sequence):
            // keep reading the next chunk.
        }
    }

    /// Returns the next normalized chunk as a valid UTF-8 `&str`
    /// (`\r\n` and lone `\r` already normalized to `\n`), or `Ok(None)`
    /// at end-of-stream. The returned slice borrows this stream and is
    /// consumed by the call (the internal cursor advances past it), so
    /// `Read` and `next_chunk` iteration must not be interleaved on a
    /// single stream instance.
    pub(crate) fn next_chunk(&mut self) -> io::Result<Option<&str>> {
        if !self.fill()? {
            return Ok(None);
        }
        let start = self.out_pos;
        let end = self.out_buf.len();
        self.out_pos = end;
        let text = std::str::from_utf8(&self.out_buf[start..end])
            .expect("normalized stream output is valid UTF-8");
        Ok(Some(text))
    }
}

impl<R: io::Read> io::Read for NormalizedUtf8Stream<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        if !self.fill()? {
            return Ok(0);
        }
        let available = &self.out_buf[self.out_pos..];
        let n = available.len().min(buf.len());
        buf[..n].copy_from_slice(&available[..n]);
        self.out_pos += n;
        if self.out_pos >= self.out_buf.len() {
            self.out_buf.clear();
            self.out_pos = 0;
        }
        Ok(n)
    }
}

fn clear_cur_para(cur_para: &mut String) {
    let was_large = cur_para.capacity() > 64 * 1024;
    cur_para.clear();
    if was_large {
        // A single oversized paragraph can leave a multi-megabyte
        // scratch buffer pinned for the rest of the load; release it.
        cur_para.shrink_to_fit();
    }
}

/// Streams `reader` paragraph by paragraph, invoking `on_para` with each
/// normalized paragraph (including its `\n` when `nl_len == 1`) in order.
///
/// Line endings `\r\n` and lone `\r` are normalized to `\n`, including a
/// `\r\n` pair split across chunk boundaries. UTF-8 is validated
/// strictly: an incomplete multi-byte sequence at end-of-stream or an
/// illegal byte sequence yields [`io::ErrorKind::InvalidData`]. The
/// segmentation is exactly splitting the normalized stream on `\n`: an
/// empty input or a trailing newline synthesizes the trailing empty
/// paragraph `("", 0)`.
///
/// Peak scratch memory is one 64 KiB read buffer plus the longest single
/// paragraph, never the whole document.
pub(crate) fn stream_normalized_paragraphs<R: io::Read, F>(
    reader: R,
    mut on_para: F,
) -> io::Result<()>
where
    F: FnMut(&str, u8) -> io::Result<()>,
{
    let mut stream = NormalizedUtf8Stream::new(reader);
    let mut cur_para = String::new();
    while let Some(chunk) = stream.next_chunk()? {
        let bytes = chunk.as_bytes();
        let mut start = 0usize;
        while start < bytes.len() {
            let Some(rel) = bytes[start..].iter().position(|&b| b == b'\n') else {
                cur_para.push_str(&chunk[start..]);
                break;
            };
            let term = start + rel;
            if cur_para.is_empty() {
                // Zero-copy fast path for plain-LF chunks.
                on_para(&chunk[start..term + 1], 1)?;
            } else {
                cur_para.push_str(&chunk[start..term]);
                cur_para.push('\n');
                on_para(&cur_para, 1)?;
                clear_cur_para(&mut cur_para);
            }
            start = term + 1;
        }
    }
    // Final paragraph: the accumulated tail, or the synthesized empty
    // paragraph when the stream is empty or ends with a newline.
    on_para(&cur_para, 0)
}

/// Streams a normalized file through [`stream_normalized_paragraphs`]
/// accumulating `(byte_len, DocHash)` in O(1) RAM. The result is
/// bit-identical to `ParagraphTree::from_reader_normalized` on the
/// same bytes (including CRLF inputs, whose normalized length/hash
/// are computed, not the raw on-disk ones).
pub(crate) fn hash_normalized_reader<R: io::Read>(reader: R) -> io::Result<(u64, DocHash)> {
    let mut total: u64 = 0;
    let mut monoid = HashMonoid::IDENTITY;
    stream_normalized_paragraphs(reader, |raw, nl_len| {
        total = total
            .checked_add(u64::try_from(raw.len()).map_err(|_| invalid_utf8_error())?)
            .ok_or_else(invalid_utf8_error)?;
        let body_len = raw.len() - nl_len as usize;
        let body = &raw[..body_len];
        let byte_len = u32::try_from(raw.len()).map_err(|_| invalid_utf8_error())?;
        let atom = para_hash_monoid(
            fnv1a64(body.as_bytes()),
            fnv1a64_hi(body.as_bytes()),
            byte_len,
            nl_len,
        );
        monoid = HashMonoid::combine(monoid, atom);
        Ok(())
    })?;
    Ok((total, monoid.to_doc_hash()))
}
