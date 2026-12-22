//! Character-based output selection, independent of rendering and ANSI styling.

use crate::ansi::Style;
use crate::runner::{OutputBuffer, OutputLine};

/// A position in the run, stable when earlier rows leave the on-screen buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Position {
    pub line: u64,
    pub column: usize,
}

/// What is remembered about a line besides its text with escape sequences.
#[derive(Clone, Copy)]
struct LineStart {
    /// The style at the start of the line.
    style: Style,
    /// Characters without escape sequences.
    columns: u32,
}

/// The lines of one output view and the selection in them.
#[derive(Default)]
pub(super) struct Selection {
    lines: OutputBuffer<LineStart>,
    anchor: Option<Position>,
    focus: Option<Position>,
}

impl Selection {
    pub fn reset(&mut self, first: u64) {
        *self = Self {
            lines: OutputBuffer::starting_at(first),
            ..Self::default()
        };
    }

    /// The run index of the first line in memory.
    pub fn first(&self) -> u64 {
        self.lines.first()
    }

    /// The run index of the next line.
    pub fn next(&self) -> u64 {
        self.lines.total()
    }

    /// The number of lines in memory.
    pub fn len(&self) -> usize {
        self.lines.len()
    }

    /// Appends a line that starts with `style` and shows `columns` characters.
    pub fn push(&mut self, line: &OutputLine, style: Style, columns: usize) {
        let columns = columns.min(u32::MAX as usize) as u32;
        self.lines
            .push(&line.text, line.stderr, LineStart { style, columns });
    }

    /// The style at the start of a row, its text with escape sequences, and whether it
    /// came from stderr.
    pub fn row(&self, row: usize) -> Option<(Style, &str, bool)> {
        let line = self.lines.line(row)?;
        Some((line.meta.style, line.text, line.stderr))
    }

    fn plain(&self, line: u64) -> String {
        self.row(line.saturating_sub(self.first()) as usize)
            .map(|(mut style, text, _)| {
                let segments = style.parse_line(text);
                segments.into_iter().map(|segment| segment.text).collect()
            })
            .unwrap_or_default()
    }

    fn length(&self, line: u64) -> usize {
        self.lines
            .line(line.saturating_sub(self.first()) as usize)
            .map_or(0, |line| line.meta.columns as usize)
    }

    fn clamp(&self, mut position: Position) -> Position {
        position.line = position.line.clamp(
            self.first(),
            self.next().saturating_sub(1).max(self.first()),
        );
        position.column = position.column.min(self.length(position.line));
        position
    }

    pub fn position(&self, row: i32, column: i32) -> Position {
        self.clamp(Position {
            line: self.first() + row.max(0) as u64,
            column: column.max(0) as usize,
        })
    }

    pub fn start(&mut self, position: Position) {
        let position = self.clamp(position);
        self.anchor = Some(position);
        self.focus = Some(position);
    }

    pub fn extend(&mut self, position: Position) {
        let position = self.clamp(position);
        self.anchor.get_or_insert(position);
        self.focus = Some(position);
    }

    pub fn clear(&mut self) {
        // Keep the caret so Shift+arrows work after a plain click or Escape.
        self.anchor = self.focus;
    }

    pub fn range(&self) -> Option<(Position, Position)> {
        let (anchor, focus) = (self.anchor?, self.focus?);
        (anchor != focus).then_some((anchor.min(focus), anchor.max(focus)))
    }

    /// The selected columns of a line, or -1 when none are selected.
    pub fn columns(&self, line: u64) -> (i32, i32) {
        self.columns_of(self.range(), line)
    }

    /// The rows whose highlight differs from the one that `before` had.
    pub fn changed_rows(&self, before: Option<(Position, Position)>) -> Vec<usize> {
        let after = self.range();
        // Between two ranges only the lines around a moved end can change.
        let (from, to) = match (before, after) {
            (Some(a), Some(b)) => (
                (a.0.line.min(b.0.line), a.0.line.max(b.0.line)),
                (a.1.line.min(b.1.line), a.1.line.max(b.1.line)),
            ),
            (Some(a), None) | (None, Some(a)) => ((a.0.line, a.1.line), (a.0.line, a.1.line)),
            (None, None) => return Vec::new(),
        };
        let lines = (from.0..=from.1).chain(to.0.max(from.1 + 1)..=to.1);
        lines
            .filter(|&line| line >= self.first() && line < self.next())
            .filter(|&line| self.columns_of(before, line) != self.columns_of(after, line))
            .map(|line| (line - self.first()) as usize)
            .collect()
    }

    fn columns_of(&self, range: Option<(Position, Position)>, line: u64) -> (i32, i32) {
        let Some((start, end)) = range else {
            return (-1, -1);
        };
        if line < start.line || line > end.line || (line == end.line && end.column == 0) {
            return (-1, -1);
        }
        let from = if line == start.line { start.column } else { 0 };
        let to = if line == end.line {
            end.column
        } else {
            self.length(line)
        };
        (from as i32, to as i32)
    }

    pub fn word(&mut self, position: Position) {
        let position = self.clamp(position);
        let chars: Vec<char> = self.plain(position.line).chars().collect();
        if chars.is_empty() {
            self.start(position);
            return;
        }
        let column = position.column.min(chars.len() - 1);
        let is_word = |c: char| c.is_alphanumeric() || "_-./\\:".contains(c);
        let mut start = column;
        let mut end = column + 1;
        if is_word(chars[column]) {
            while start > 0 && is_word(chars[start - 1]) {
                start -= 1;
            }
            while end < chars.len() && is_word(chars[end]) {
                end += 1;
            }
        }
        self.start(Position {
            column: start,
            ..position
        });
        self.extend(Position {
            column: end,
            ..position
        });
    }

    pub fn line(&mut self, position: Position) {
        let position = self.clamp(position);
        self.start(Position {
            column: 0,
            ..position
        });
        self.extend(Position {
            column: self.length(position.line),
            ..position
        });
    }

    pub fn all(&mut self) {
        if self.lines.len() == 0 {
            return;
        }
        self.start(Position {
            line: self.first(),
            column: 0,
        });
        let line = self.next() - 1;
        self.extend(Position {
            line,
            column: self.length(line),
        });
    }

    pub fn key(&mut self, key: &str) {
        if self.lines.len() == 0 {
            return;
        }
        let mut position = self.focus.unwrap_or(Position {
            line: self.first(),
            column: 0,
        });
        self.anchor.get_or_insert(position);
        match key {
            "left" if position.column > 0 => position.column -= 1,
            "left" if position.line > self.first() => {
                position.line -= 1;
                position.column = self.length(position.line);
            }
            "right" if position.column < self.length(position.line) => position.column += 1,
            "right" if position.line + 1 < self.next() => {
                position.line += 1;
                position.column = 0;
            }
            "up" => position.line = position.line.saturating_sub(1),
            "down" => position.line = position.line.saturating_add(1),
            "home" => position.column = 0,
            "end" => position.column = self.length(position.line),
            _ => {}
        }
        self.focus = Some(self.clamp(position));
    }

    pub fn focus_row(&self) -> i32 {
        self.focus
            .map_or(-1, |p| p.line.saturating_sub(self.first()) as i32)
    }

    pub fn trim(&mut self, limit: usize) {
        self.lines.trim(limit);
        if self.lines.len() == 0 {
            self.anchor = None;
            self.focus = None;
            return;
        }
        // Endpoints removed by trimming land at the start of the first surviving line.
        for anchor in [true, false] {
            let endpoint = if anchor { self.anchor } else { self.focus };
            let endpoint = endpoint.map(|p| {
                self.clamp(if p.line < self.first() {
                    Position {
                        line: self.first(),
                        column: 0,
                    }
                } else {
                    p
                })
            });
            if anchor {
                self.anchor = endpoint;
            } else {
                self.focus = endpoint;
            }
        }
    }

    pub fn text(&self) -> String {
        let Some((start, end)) = self.range() else {
            return String::new();
        };
        let last = if end.column == 0 {
            end.line.saturating_sub(1)
        } else {
            end.line
        };
        (start.line..=last)
            .map(|line| {
                let from = if line == start.line { start.column } else { 0 };
                let to = if line == end.line {
                    end.column
                } else {
                    self.length(line)
                };
                self.plain(line)
                    .chars()
                    .skip(from)
                    .take(to.saturating_sub(from))
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\r\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output() -> Selection {
        let mut selection = Selection::default();
        selection.reset(40);
        for text in ["alpha βeta", "C:\\src\\my-app.rs ready", "done"] {
            let line = OutputLine {
                text: text.into(),
                stderr: false,
                step: 0,
            };
            selection.push(&line, Style::default(), text.chars().count());
        }
        selection
    }

    #[test]
    fn multiline_and_reversed_ranges_use_character_columns_and_crlf() {
        let mut selection = output();
        selection.start(selection.position(0, 6));
        selection.extend(selection.position(2, 2));
        assert_eq!(selection.text(), "βeta\r\nC:\\src\\my-app.rs ready\r\ndo");
        let expected = selection.text();
        let (start, end) = selection.range().unwrap();
        selection.start(end);
        selection.extend(start);
        assert_eq!(selection.text(), expected);
        assert_eq!(selection.columns(41), (0, 22));
    }

    #[test]
    fn only_rows_with_another_highlight_change() {
        let mut selection = output();
        selection.start(selection.position(0, 2));
        selection.extend(selection.position(1, 4));
        let before = selection.range();
        assert_eq!(selection.changed_rows(None), [0, 1]);
        assert!(selection.changed_rows(before).is_empty());
        selection.extend(selection.position(2, 1));
        assert_eq!(selection.changed_rows(before), [1, 2]);
        let before = selection.range();
        selection.clear();
        assert_eq!(selection.changed_rows(before), [0, 1, 2]);
    }

    #[test]
    fn column_zero_end_does_not_append_an_empty_line() {
        let mut selection = output();
        selection.start(selection.position(0, 0));
        selection.extend(selection.position(1, 0));
        assert_eq!(selection.text(), "alpha βeta");
        assert_eq!(selection.columns(41), (-1, -1));
    }

    #[test]
    fn word_line_all_and_clear() {
        let mut selection = output();
        selection.word(selection.position(1, 9));
        assert_eq!(selection.text(), "C:\\src\\my-app.rs");
        selection.line(selection.position(0, 3));
        assert_eq!(selection.text(), "alpha βeta");
        selection.all();
        assert_eq!(
            selection.text(),
            "alpha βeta\r\nC:\\src\\my-app.rs ready\r\ndone"
        );
        selection.clear();
        assert_eq!(selection.text(), "");
    }

    #[test]
    fn clamps_positions_and_retains_stable_run_indices_on_trim() {
        let mut selection = output();
        selection.start(selection.position(-1, -1));
        selection.extend(selection.position(999, 999));
        selection.trim(2);
        let (start, end) = selection.range().unwrap();
        assert_eq!(
            start,
            Position {
                line: 41,
                column: 0
            }
        );
        assert_eq!(
            end,
            Position {
                line: 42,
                column: 4
            }
        );
        assert_eq!(selection.text(), "C:\\src\\my-app.rs ready\r\ndone");
        selection.trim(0);
        assert!(selection.range().is_none());
    }

    #[test]
    fn shift_keys_cross_line_boundaries_and_clamp_short_lines() {
        let mut selection = output();
        selection.start(selection.position(0, 9));
        selection.key("right");
        selection.key("right");
        assert_eq!(
            selection.focus.unwrap(),
            Position {
                line: 41,
                column: 0
            }
        );
        selection.key("left");
        assert_eq!(selection.focus.unwrap().column, 10);
        selection.key("down");
        selection.key("down");
        assert_eq!(selection.focus.unwrap().column, 4);
        selection.key("home");
        assert_eq!(selection.focus.unwrap().column, 0);
        selection.key("end");
        assert_eq!(selection.focus.unwrap().column, 4);
        selection.reset(0);
        selection.all();
        selection.key("up");
        assert_eq!(selection.text(), "");
    }
}
