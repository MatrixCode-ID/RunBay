//! Output lines kept in compact blocks instead of one allocation per line.

use std::collections::VecDeque;
use std::ops::Range;

use super::OutputLine;

/// Lines per block. A whole block is released at once, so this also bounds how many
/// dropped lines stay allocated.
const BLOCK_LINES: usize = 256;

/// A line in an [`OutputBuffer`].
pub(crate) struct LineRef<'a, M> {
    /// The original text, including escape sequences.
    pub(crate) text: &'a str,
    /// Whether the line came from stderr.
    pub(crate) stderr: bool,
    /// What the owner of the buffer stored with the line.
    pub(crate) meta: M,
}

/// Consecutive lines in one text buffer, without separators.
struct Block<M> {
    text: String,
    /// The end of each line in `text`.
    ends: Vec<usize>,
    /// One bit per line: the line came from stderr.
    stderr: [u64; BLOCK_LINES / 64],
    meta: Vec<M>,
}

impl<M: Copy> Block<M> {
    fn new() -> Self {
        Self {
            text: String::new(),
            ends: Vec::new(),
            stderr: [0; BLOCK_LINES / 64],
            meta: Vec::new(),
        }
    }

    fn push(&mut self, text: &str, stderr: bool, meta: M) {
        let index = self.ends.len();
        if stderr {
            self.stderr[index / 64] |= 1 << (index % 64);
        }
        self.text.push_str(text);
        self.ends.push(self.text.len());
        self.meta.push(meta);
    }

    fn line(&self, index: usize) -> LineRef<'_, M> {
        let start = index.checked_sub(1).map_or(0, |before| self.ends[before]);
        LineRef {
            text: &self.text[start..self.ends[index]],
            stderr: self.stderr[index / 64] & (1 << (index % 64)) != 0,
            meta: self.meta[index],
        }
    }

    fn shrink(&mut self) {
        self.text.shrink_to_fit();
        self.ends.shrink_to_fit();
        self.meta.shrink_to_fit();
    }
}

/// The last lines of a run, each with a value of type `M`. Every block except the last
/// one is full.
pub(crate) struct OutputBuffer<M = ()> {
    blocks: VecDeque<Block<M>>,
    /// Index (from the start of the run) of the first line in memory.
    first: u64,
    /// Lines at the start of the first block that are already beyond the limit.
    dropped: usize,
    len: usize,
    limit: usize,
}

impl<M: Copy> Default for OutputBuffer<M> {
    fn default() -> Self {
        Self::starting_at(0)
    }
}

impl<M: Copy> OutputBuffer<M> {
    /// An empty buffer that keeps the last `limit` lines.
    pub(super) fn new(limit: usize) -> Self {
        Self {
            limit,
            ..Self::starting_at(0)
        }
    }

    /// An empty buffer without a limit whose first line has the index `first`.
    pub(crate) fn starting_at(first: u64) -> Self {
        Self {
            blocks: VecDeque::new(),
            first,
            dropped: 0,
            len: 0,
            limit: usize::MAX,
        }
    }

    /// Appends a line and drops the oldest one when the limit is exceeded.
    pub(crate) fn push(&mut self, text: &str, stderr: bool, meta: M) {
        if self
            .blocks
            .back()
            .is_none_or(|block| block.ends.len() == BLOCK_LINES)
        {
            if let Some(full) = self.blocks.back_mut() {
                full.shrink();
            }
            self.blocks.push_back(Block::new());
        }
        if let Some(block) = self.blocks.back_mut() {
            block.push(text, stderr, meta);
        }
        self.len += 1;
        self.trim(self.limit);
    }

    /// Drops the oldest lines beyond `limit`.
    pub(crate) fn trim(&mut self, limit: usize) {
        let excess = self.len.saturating_sub(limit);
        self.len -= excess;
        self.first += excess as u64;
        self.dropped += excess;
        while self.dropped >= BLOCK_LINES {
            self.blocks.pop_front();
            self.dropped -= BLOCK_LINES;
        }
    }

    /// Index (from the start of the run) of the first line in memory.
    pub(crate) fn first(&self) -> u64 {
        self.first
    }

    /// Number of lines in memory.
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Number of lines produced so far, including dropped ones.
    pub(crate) fn total(&self) -> u64 {
        self.first + self.len as u64
    }

    /// A line in memory; `index` counts from the first one.
    pub(crate) fn line(&self, index: usize) -> Option<LineRef<'_, M>> {
        (index < self.len).then(|| {
            let index = index + self.dropped;
            self.blocks[index / BLOCK_LINES].line(index % BLOCK_LINES)
        })
    }

    /// Copies lines; `range` counts from the first line in memory and may reach beyond
    /// the last one.
    pub(super) fn get(&self, range: Range<usize>) -> Vec<OutputLine>
    where
        M: Into<u8>,
    {
        let end = range.end.min(self.len);
        (range.start.min(end)..end)
            .filter_map(|index| self.line(index))
            .map(|line| OutputLine {
                text: line.text.to_string(),
                stderr: line.stderr,
                step: line.meta.into(),
            })
            .collect()
    }

    /// Copies the lines in memory that belong to pipeline step `step`.
    pub(super) fn get_step(&self, step: u8) -> Vec<OutputLine>
    where
        M: Into<u8>,
    {
        (0..self.len)
            .filter_map(|index| self.line(index))
            .filter(|line| line.meta.into() == step)
            .map(|line| OutputLine {
                text: line.text.to_string(),
                stderr: line.stderr,
                step,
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
            step: (index % 3) as u8,
        }
    }

    #[test]
    fn matches_a_plain_list_of_lines() {
        for limit in [1, 100, 255, 256, 257, 700, 5000] {
            let mut buffer = OutputBuffer::<u8>::new(limit);
            let mut plain: VecDeque<OutputLine> = VecDeque::new();
            for count in 1..=2000 {
                buffer.push(&line(count).text, line(count).stderr, line(count).step);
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
                    let of_step: Vec<_> = plain
                        .iter()
                        .filter(|line| line.step == 2)
                        .cloned()
                        .collect();
                    assert_eq!(buffer.get_step(2), of_step);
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
        let mut buffer = OutputBuffer::<u8>::new(100);
        assert!(buffer.get(0..10).is_empty());
        buffer.finish();
        assert_eq!((buffer.first(), buffer.total()), (0, 0));
    }
}
