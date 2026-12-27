//! When each row of a terminal came.

use std::collections::VecDeque;
use std::sync::Arc;

use alacritty_terminal::Term;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::Line;

use crate::search::wraps;

/// Shown as wide as this.
pub const COLUMNS: usize = "00:00:00.000".len();

#[derive(Default)]
pub struct Times {
    /// One for each row, from the oldest in the history. Empty rows have none.
    rows: VecDeque<Option<Arc<str>>>,
}

impl Times {
    /// Marks the rows that have text since now. The ones before `first` did not change.
    pub fn stamp<T>(&mut self, term: &Term<T>, first: usize, now: &Arc<str>) {
        self.rows.resize(term.total_lines(), None);
        for (row, time) in self.rows.iter_mut().enumerate().skip(first) {
            if term.grid()[term.topmost_line() + row].is_clear() {
                *time = None;
            } else {
                time.get_or_insert_with(|| now.clone());
            }
        }
    }

    /// The oldest rows left the history.
    pub fn forget(&mut self, rows: usize) {
        self.rows.drain(..rows.min(self.rows.len()));
    }

    pub fn clear(&mut self) {
        self.rows.clear();
    }

    /// Runs what changes the width of the terminal. Rows change with it, and lines do not.
    pub fn keep<T>(&mut self, term: &mut Term<T>, resize: impl FnOnce(&mut Term<T>)) {
        // Counted from the line of the cursor, as the oldest ones may be lost.
        let (starts, cursor) = lines(term);
        let mut times: VecDeque<_> = starts.iter().map(|row| self.rows.get(*row).cloned().flatten()).collect();
        resize(term);
        let (starts, now) = lines(term);
        times.drain(..cursor.saturating_sub(now));
        self.rows.clear();
        self.rows.resize(term.total_lines(), None);
        // Every row of a line has its time, as the first ones may leave the history before the others.
        let first = now.saturating_sub(cursor);
        let ends = starts.iter().skip(first + 1).copied().chain([term.total_lines()]);
        for ((start, end), time) in starts.iter().skip(first).zip(ends).zip(times) {
            self.rows.range_mut(*start..end).for_each(|row| row.clone_from(&time));
        }
    }

    /// The time to show beside a row: only the first of a line has it.
    pub fn of<T>(&self, term: &Term<T>, line: Line) -> Option<&str> {
        if line > term.topmost_line() && wraps(term, line - 1) {
            return None;
        }
        self.rows.get((line - term.topmost_line()).0 as usize)?.as_deref()
    }
}

/// The first row of each line, and which line has the cursor.
fn lines<T>(term: &Term<T>) -> (Vec<usize>, usize) {
    let top = term.topmost_line();
    let starts: Vec<_> = (0..term.total_lines()).filter(|row| *row == 0 || !wraps(term, top + *row - 1)).collect();
    let cursor = (term.grid().cursor.point.line - top).0 as usize;
    let line = starts.partition_point(|row| *row <= cursor) - 1;
    (starts, line)
}

/// Splits after what erases text, so that a line written in place of another gets its own time.
pub fn split_at_erasures(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut escape = false;
    bytes.split_inclusive(move |byte| match byte {
        0x1b => {
            escape = true;
            false
        }
        b'[' | b'?' | b';' | b'0'..=b'9' => false,
        // Erase in display, erase in line, and reset.
        _ => std::mem::take(&mut escape) && matches!(byte, b'J' | b'K' | b'c'),
    })
}
