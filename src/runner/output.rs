//! The output of one run, kept in compact blocks instead of one allocation per line.

use std::collections::VecDeque;
use std::ops::Range;

use super::OutputLine;

/// Lines per block. A whole block is released at once, so this also bounds how many
/// dropped lines stay allocated.
const BLOCK_LINES: usize = 256;

/// Consecutive lines in one text buffer, without separators.
#[derive(Default)]
struct Block {
    text: String,
    /// The end of each line in `text`.
    ends: Vec<usize>,
    /// One bit per line: the line came from stderr.
    stderr: [u64; BLOCK_LINES / 64],
}

impl Block {
    fn push(&mut self, line: &OutputLine) {
        let index = self.ends.len();
        if line.stderr {
            self.stderr[index / 64] |= 1 << (index % 64);
        }
        self.text.push_str(&line.text);
        self.ends.push(self.text.len());
    }

    fn line(&self, index: usize) -> OutputLine {
        let start = index.checked_sub(1).map_or(0, |before| self.ends[before]);
        OutputLine {
            text: self.text[start..self.ends[index]].to_string(),
            stderr: self.stderr[index / 64] & (1 << (index % 64)) != 0,
        }
    }

    fn shrink(&mut self) {
        self.text.shrink_to_fit();
        self.ends.shrink_to_fit();
    }
}

/// The last `limit` lines of a run. Every block except the last one is full.
pub(super) struct OutputBuffer {
    blocks: VecDeque<Block>,
    /// Index (from the start of the run) of the first line in memory.
    first: u64,
    /// Lines at the start of the first block that are already beyond the limit.
    dropped: usize,
    len: usize,
    limit: usize,
}

impl OutputBuffer {
    /// An empty buffer that keeps the last `limit` lines.
    pub(super) fn new(limit: usize) -> Self {
        Self {
            blocks: VecDeque::new(),
            first: 0,
            dropped: 0,
            len: 0,
            limit,
        }
    }

    /// Appends a line and drops the oldest one when the limit is exceeded.
    pub(super) fn push(&mut self, line: &OutputLine) {
        if self
            .blocks
            .back()
            .is_none_or(|block| block.ends.len() == BLOCK_LINES)
        {
            if let Some(full) = self.blocks.back_mut() {
                full.shrink();
            }
            self.blocks.push_back(Block::default());
        }
        if let Some(block) = self.blocks.back_mut() {
            block.push(line);
        }
        self.len += 1;
        if self.len > self.limit {
            self.len -= 1;
            self.first += 1;
            self.dropped += 1;
            if self.dropped == BLOCK_LINES {
                self.blocks.pop_front();
                self.dropped = 0;
            }
        }
    }

    /// Index (from the start of the run) of the first line in memory.
    pub(super) fn first(&self) -> u64 {
        self.first
    }

    /// Number of lines in memory.
    pub(super) fn len(&self) -> usize {
        self.len
    }

    /// Number of lines produced so far, including dropped ones.
    pub(super) fn total(&self) -> u64 {
        self.first + self.len as u64
    }

    /// Copies lines; `range` counts from the first line in memory and may reach beyond
    /// the last one.
    pub(super) fn get(&self, range: Range<usize>) -> Vec<OutputLine> {
        let end = range.end.min(self.len);
        (range.start.min(end)..end)
            .map(|index| {
                let index = index + self.dropped;
                self.blocks[index / BLOCK_LINES].line(index % BLOCK_LINES)
            })
            .collect()
    }

    /// Releases spare memory once no more lines follow.
    pub(super) fn finish(&mut self) {
        if let Some(block) = self.blocks.back_mut() {
            block.shrink();
        }
        self.blocks.shrink_to_fit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(index: usize) -> OutputLine {
        OutputLine {
            text: match index % 5 {
                0 => String::new(),
                1 => format!("\u{1b}[31merror {index}\u{1b}[0m"),
                2 => format!("Größe → {index} 日本"),
                _ => "x".repeat(index % 97),
            },
            stderr: index.is_multiple_of(3),
        }
    }

    #[test]
    fn matches_a_plain_list_of_lines() {
        for limit in [1, 100, 255, 256, 257, 700, 5000] {
            let mut buffer = OutputBuffer::new(limit);
            let mut plain: VecDeque<OutputLine> = VecDeque::new();
            for count in 1..=2000 {
                buffer.push(&line(count));
                plain.push_back(line(count));
                if plain.len() > limit {
                    plain.pop_front();
                }
                assert_eq!(buffer.total(), count as u64);
                assert_eq!(buffer.len(), plain.len());
                assert_eq!(buffer.first(), (count - plain.len()) as u64);
                // Allocated blocks stay within the limit plus the two partial ones.
                assert!(buffer.blocks.len() <= limit / BLOCK_LINES + 2);
                if count % 83 == 0 || count == 2000 {
                    let expected: Vec<_> = plain.iter().cloned().collect();
                    assert_eq!(buffer.get(0..usize::MAX), expected);
                    for (from, length) in [(0, 1), (7, 300), (limit / 2, limit), (limit, 5)] {
                        let expected: Vec<_> =
                            plain.iter().skip(from).take(length).cloned().collect();
                        assert_eq!(buffer.get(from..from + length), expected);
                    }
                }
            }
            buffer.finish();
            let expected: Vec<_> = plain.into_iter().collect();
            assert_eq!(buffer.get(0..buffer.len()), expected);
            let last = buffer.blocks.back().unwrap();
            assert_eq!(last.text.capacity(), last.text.len());
        }
    }

    #[test]
    fn an_empty_buffer_returns_no_lines() {
        let mut buffer = OutputBuffer::new(100);
        assert!(buffer.get(0..10).is_empty());
        buffer.finish();
        assert_eq!((buffer.first(), buffer.total()), (0, 0));
    }
}
