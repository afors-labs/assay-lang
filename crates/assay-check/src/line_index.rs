//! Byte offsets ↔ (line, UTF-16 column), as LSP positions use.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Pos {
    pub line: u32,
    /// UTF-16 code units from the start of the line.
    pub col: u32,
}

pub struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    pub fn new(text: &str) -> Self {
        let mut starts = vec![0];
        for (i, b) in text.bytes().enumerate() {
            if b == b'\n' {
                starts.push(i + 1);
            }
        }
        LineIndex { starts }
    }

    pub fn pos(&self, text: &str, offset: usize) -> Pos {
        let mut offset = offset.min(text.len());
        let line = self.starts.partition_point(|s| *s <= offset) - 1;
        let start = self.starts[line];
        while offset > start && !text.is_char_boundary(offset) {
            offset -= 1;
        }
        let col = text[start..offset].encode_utf16().count();
        Pos { line: line as u32, col: col as u32 }
    }

    pub fn offset(&self, text: &str, pos: Pos) -> usize {
        let line = (pos.line as usize).min(self.starts.len() - 1);
        let start = self.starts[line];
        let slice = self.line_text(text, line);
        let mut units = 0u32;
        for (i, ch) in slice.char_indices() {
            if units >= pos.col {
                return start + i;
            }
            units += ch.len_utf16() as u32;
        }
        start + slice.len()
    }

    /// The 1-based line and column, for terminal output.
    pub fn human(&self, text: &str, offset: usize) -> (usize, usize) {
        let p = self.pos(text, offset);
        (p.line as usize + 1, p.col as usize + 1)
    }

    pub fn line_text<'a>(&self, text: &'a str, line: usize) -> &'a str {
        let line = line.min(self.starts.len() - 1);
        let start = self.starts[line];
        let end = self.starts.get(line + 1).copied().unwrap_or(text.len());
        text[start..end].trim_end_matches(['\n', '\r'])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_with_wide_chars() {
        let text = "ab\n→x\n";
        let li = LineIndex::new(text);
        let off = "ab\n→".len();
        assert_eq!(li.pos(text, off), Pos { line: 1, col: 1 });
        assert_eq!(li.offset(text, Pos { line: 1, col: 1 }), off);
    }

    #[test]
    fn offset_clamps_col_past_eol() {
        let lf = "ab\ncd\n";
        let li = LineIndex::new(lf);
        // Column past EOL clamps to the end of line 0 (before '\n'), not onto line 1.
        assert_eq!(li.offset(lf, Pos { line: 0, col: 2 }), 2);
        assert_eq!(li.offset(lf, Pos { line: 0, col: 99 }), 2);
        assert_eq!(li.offset(lf, Pos { line: 1, col: 99 }), 5);
        assert_eq!(li.offset(lf, Pos { line: 99, col: 99 }), lf.len());

        let crlf = "ab\r\ncd\r\n";
        let li_crlf = LineIndex::new(crlf);
        // Excludes trailing '\r' and '\n'.
        assert_eq!(li_crlf.line_text(crlf, 0), "ab");
        assert_eq!(li_crlf.offset(crlf, Pos { line: 0, col: 2 }), 2);
        assert_eq!(li_crlf.offset(crlf, Pos { line: 0, col: 99 }), 2);
        assert_eq!(li_crlf.offset(crlf, Pos { line: 1, col: 99 }), 6);
    }

    #[test]
    fn pos_clamps_non_char_boundary() {
        let text = "a→😀b";
        let li = LineIndex::new(text);
        // '→' occupies bytes 1..4; '😀' occupies bytes 4..8 (2 UTF-16 code units).
        assert_eq!(li.pos(text, 1), Pos { line: 0, col: 1 });
        assert_eq!(li.pos(text, 2), Pos { line: 0, col: 1 });
        assert_eq!(li.pos(text, 3), Pos { line: 0, col: 1 });
        assert_eq!(li.pos(text, 4), Pos { line: 0, col: 2 });
        assert_eq!(li.pos(text, 5), Pos { line: 0, col: 2 });
        assert_eq!(li.pos(text, 7), Pos { line: 0, col: 2 });
        assert_eq!(li.pos(text, 8), Pos { line: 0, col: 4 });
        assert_eq!(li.pos(text, 999), Pos { line: 0, col: 5 });
    }
}
