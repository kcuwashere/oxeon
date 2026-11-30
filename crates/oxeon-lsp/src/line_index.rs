//! Conversion between byte offsets and LSP positions.
//!
//! LSP positions count UTF-16 code units by default, so a column is not a
//! byte offset as soon as a line contains non-ASCII text.

use lsp_types::{Position, Range};
use oxeon_diagnostics::Span;

pub struct LineIndex<'a> {
    text: &'a str,
    /// Where `text` starts in the text offsets are in (see
    /// [`LineIndex::window`]).
    base: u32,
    /// Byte offset where each line starts.
    line_starts: Vec<u32>,
}

impl<'a> LineIndex<'a> {
    pub fn new(text: &'a str) -> Self {
        Self::window(text, 0, text.len() as u32)
    }

    /// The file `full[start..start + len]`: positions are in it, offsets in
    /// `full` (a program's text, with this file in one piece).
    pub fn window(full: &'a str, start: u32, len: u32) -> Self {
        let end = (start + len).min(full.len() as u32);
        let text = &full[start.min(end) as usize..end as usize];
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(i, _)| i as u32 + 1));
        Self {
            text,
            base: start,
            line_starts,
        }
    }

    pub fn position(&self, offset: u32) -> Position {
        let offset = offset.saturating_sub(self.base).min(self.text.len() as u32);
        let line = self.line_starts.partition_point(|&start| start <= offset) - 1;
        let line_start = self.line_starts[line] as usize;
        let character = self.text[line_start..offset as usize]
            .encode_utf16()
            .count();
        Position::new(line as u32, character as u32)
    }

    /// The byte offset of an LSP position (UTF-16 columns), clamped to the
    /// line and the text.
    pub fn offset(&self, position: Position) -> u32 {
        self.base + self.local_offset(position)
    }

    fn local_offset(&self, position: Position) -> u32 {
        let Some(&line_start) = self.line_starts.get(position.line as usize) else {
            return self.text.len() as u32;
        };
        let line_end = self
            .line_starts
            .get(position.line as usize + 1)
            .map_or(self.text.len(), |&next| next as usize - 1);
        let line = &self.text[line_start as usize..line_end];
        let mut units = 0u32;
        for (i, c) in line.char_indices() {
            if units >= position.character {
                return line_start + i as u32;
            }
            units += c.len_utf16() as u32;
        }
        line_end as u32
    }

    pub fn range(&self, span: Span) -> Range {
        Range::new(self.position(span.start), self.position(span.end))
    }

    pub fn line(&self, offset: u32) -> u32 {
        self.position(offset).line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_positions() {
        let index = LineIndex::new("ab\ncd\n");
        assert_eq!(index.position(0), Position::new(0, 0));
        assert_eq!(index.position(4), Position::new(1, 1));
        assert_eq!(index.position(6), Position::new(2, 0));
    }

    #[test]
    fn offsets_round_trip() {
        let text = "fn é() {}\n  x𝄞y\n";
        let index = LineIndex::new(text);
        for (offset, _) in text.char_indices() {
            let offset = offset as u32;
            assert_eq!(
                index.offset(index.position(offset)),
                offset,
                "offset {offset}"
            );
        }
        // Past the end of a line clamps to the line end.
        assert_eq!(
            index.offset(Position::new(0, 99)),
            text.find('\n').unwrap() as u32
        );
    }

    #[test]
    fn columns_count_utf16_units() {
        // `é` is 2 bytes in UTF-8 and 1 unit in UTF-16; `𝄞` is 4 bytes and 2 units.
        let text = "é𝄞x";
        let index = LineIndex::new(text);
        assert_eq!(
            index.position(text.find('x').unwrap() as u32),
            Position::new(0, 3)
        );
    }
}
