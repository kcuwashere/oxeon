//! Conversion between byte offsets and LSP positions.
//!
//! LSP positions count UTF-16 code units by default, so a column is not a
//! byte offset as soon as a line contains non-ASCII text.

use lsp_types::{Position, Range};
use oxeon_diagnostics::Span;

pub struct LineIndex<'a> {
    text: &'a str,
    /// Byte offset where each line starts.
    line_starts: Vec<u32>,
}

impl<'a> LineIndex<'a> {
    pub fn new(text: &'a str) -> Self {
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(i, _)| i as u32 + 1));
        Self { text, line_starts }
    }

    pub fn position(&self, offset: u32) -> Position {
        let offset = offset.min(self.text.len() as u32);
        let line = self.line_starts.partition_point(|&start| start <= offset) - 1;
        let line_start = self.line_starts[line] as usize;
        let character = self.text[line_start..offset as usize]
            .encode_utf16()
            .count();
        Position::new(line as u32, character as u32)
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
