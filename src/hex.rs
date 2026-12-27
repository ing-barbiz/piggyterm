//! The last bytes received, shown as hexadecimal numbers.

use std::collections::VecDeque;
use std::fmt::Write;

use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, RichText, ScrollArea};

use crate::theme;

/// As many rows of 16 bytes as the terminal has.
const KEPT: usize = 20_000 * 16;

#[derive(Default)]
pub struct Bytes {
    data: VecDeque<u8>,
    /// How many bytes came before the first one kept. Always a multiple of 16.
    start: usize,
}

impl Bytes {
    pub fn push(&mut self, bytes: &[u8]) {
        self.data.extend(bytes);
        let excess = self.data.len().saturating_sub(KEPT).next_multiple_of(16);
        self.data.drain(..excess);
        self.start += excess;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The position of a row, its bytes, and their characters.
    fn row(&self, row: usize, width: usize) -> [String; 3] {
        let first = row * width;
        let bytes = self.data.range(first..(first + width).min(self.data.len()));
        let mut hex = String::new();
        let mut text = String::new();
        for (i, byte) in bytes.enumerate() {
            let _ = write!(hex, "{}{byte:02X} ", if i == 8 { " " } else { "" });
            text.push(if (0x20..0x7f).contains(byte) { *byte as char } else { '.' });
        }
        // Three columns for each byte, and one between two groups of eight.
        let columns = width * 3 + width / 16;
        [format!("{:08X}  ", self.start + first), format!("{hex:columns$} "), text]
    }

    pub fn show(&self, ui: &mut egui::Ui) {
        if self.data.is_empty() {
            ui.label(RichText::new("The bytes received appear here").color(theme::MUTED));
            return;
        }
        let font = theme::terminal_font(ui);
        let run = ui.painter().layout_no_wrap("0".repeat(100), font.clone(), theme::TEXT);
        // A row of 16 has 77 characters.
        let width = if ui.available_width() >= run.size().x * 0.79 { 16 } else { 8 };
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.spacing_mut().interact_size.y = 0.0;
        let area = ScrollArea::both().auto_shrink(false).stick_to_bottom(true);
        area.show_rows(ui, run.size().y.round(), self.data.len().div_ceil(width), |ui, rows| {
            for row in rows {
                let mut job = LayoutJob::default();
                for (text, color) in self.row(row, width).iter().zip([theme::MUTED, theme::TEXT, theme::PINK]) {
                    job.append(text, 0.0, TextFormat { font_id: font.clone(), color, ..Default::default() });
                }
                ui.add(egui::Label::new(job).extend());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_have_position_bytes_and_characters() {
        let mut bytes = Bytes::default();
        bytes.push(b"0123456789abcdef\x00\xffA");
        let [position, hex, text] = bytes.row(0, 16);
        assert_eq!(position, "00000000  ");
        assert_eq!(hex, "30 31 32 33 34 35 36 37  38 39 61 62 63 64 65 66  ");
        assert_eq!(text, "0123456789abcdef");
        let [position, last, text] = bytes.row(1, 16);
        assert_eq!((position.as_str(), text.as_str()), ("00000010  ", "..A"));
        assert!(last.starts_with("00 FF 41 ") && last.len() == hex.len());
        assert_eq!(bytes.row(1, 8)[2], "89abcdef");
    }

    #[test]
    fn only_the_last_bytes_are_kept() {
        let mut bytes = Bytes::default();
        bytes.push(&vec![b'x'; KEPT]);
        assert_eq!((bytes.start, bytes.data.len()), (0, KEPT));
        bytes.push(b"y");
        assert_eq!((bytes.start, bytes.data.len()), (16, KEPT - 15));
        assert_eq!(bytes.row(0, 16)[0], "00000010  ");
        bytes.clear();
        assert_eq!((bytes.start, bytes.data.len()), (0, 0));
    }
}
