//! Terminal emulation and the widget that draws it.

use std::sync::mpsc::Sender;

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode, viewport_to_point};
use alacritty_terminal::vte::ansi::{CursorShape, Processor};
use eframe::egui::{self, Align2, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

use crate::log::Log;
use crate::platform::COPY_INTERRUPTS;
use crate::search::Search;
use crate::{keys, theme};

const FONT: FontId = FontId::monospace(14.0);
const HISTORY: usize = 20_000;
/// The history grows a little more before it is cut, so that every row that leaves it is counted.
const SLACK: usize = 6_000;
const CUT_AFTER: usize = 1_000;
/// Even if made of empty lines only, this fits in the slack.
const FEED: usize = 4_096;

#[derive(Clone, Copy, PartialEq)]
struct Size {
    columns: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.columns
    }
}

/// Collects the replies the emulator wants to send, such as cursor reports.
#[derive(Clone)]
struct Replies(Sender<String>);

impl EventListener for Replies {
    fn send_event(&self, event: Event) {
        if let Event::PtyWrite(text) = event {
            let _ = self.0.send(text);
        }
    }
}

pub struct Terminal {
    term: Term<Replies>,
    parser: Processor,
    replies: std::sync::mpsc::Receiver<String>,
    reply_to: Option<Sender<Vec<u8>>>,
    size: Size,
    wheel: f32,
    lf_is_newline: bool,
    /// Where to save what is received.
    pub log: Option<Log>,
    pub search: Search,
    /// Changes with what is in the terminal.
    version: u64,
    /// How many rows left the history.
    dropped: i64,
}

impl Terminal {
    pub fn new(lf_is_newline: bool) -> Self {
        let size = Size { columns: 80, lines: 24 };
        let (tx, replies) = std::sync::mpsc::channel();
        let config = Config { scrolling_history: HISTORY + SLACK, ..Default::default() };
        Self {
            term: Term::new(config, &size, Replies(tx)),
            parser: Processor::new(),
            replies,
            reply_to: None,
            size,
            wheel: 0.0,
            lf_is_newline,
            log: None,
            search: Search::default(),
            version: 0,
            dropped: 0,
        }
    }

    /// Columns and lines.
    pub fn size(&self) -> (usize, usize) {
        (self.size.columns, self.size.lines)
    }

    pub fn set_reply_channel(&mut self, tx: Sender<Vec<u8>>) {
        self.reply_to = Some(tx);
    }

    pub fn set_lf_is_newline(&mut self, on: bool) {
        self.lf_is_newline = on;
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.version += 1;
        if let Some(log) = &mut self.log {
            log.feed(bytes);
        }
        for bytes in bytes.chunks(FEED) {
            self.advance(bytes);
        }
        for reply in self.replies.try_iter() {
            if let Some(tx) = &self.reply_to {
                let _ = tx.send(reply.into_bytes());
            }
        }
    }

    fn advance(&mut self, bytes: &[u8]) {
        let history =
            |term: &Term<Replies>| (!term.mode().contains(TermMode::ALT_SCREEN)).then(|| term.grid().history_size());
        let before = history(&self.term);
        if self.lf_is_newline {
            for part in bytes.split_inclusive(|b| *b == b'\n') {
                if let Some(line) = part.strip_suffix(b"\n") {
                    self.parser.advance(&mut self.term, line);
                    self.parser.advance(&mut self.term, b"\r\n");
                } else {
                    self.parser.advance(&mut self.term, part);
                }
            }
        } else {
            self.parser.advance(&mut self.term, bytes);
        }
        // Full-screen programs have a screen of their own, without history.
        let (Some(before), Some(after)) = (before, history(&self.term)) else { return };
        if after < before {
            // The program cleared it.
            self.dropped += (before - after) as i64;
        } else if after > HISTORY + CUT_AFTER {
            self.dropped += (after - HISTORY) as i64;
            let grid = self.term.grid_mut();
            grid.update_history(HISTORY);
            grid.update_history(HISTORY + SLACK);
            let top = self.term.topmost_line();
            self.term.selection = self.term.selection.take().filter(|s| !s.intersects_range(..top));
        }
    }

    fn resize(&mut self, size: Size) {
        if size == self.size {
            return;
        }
        let same_rows = size.columns == self.size.columns || self.term.mode().contains(TermMode::ALT_SCREEN);
        self.size = size;
        self.version += 1;
        if same_rows {
            self.term.resize(size);
        } else {
            self.search.keep_chosen(&mut self.term, self.dropped, |term| term.resize(size));
        }
    }

    #[cfg(test)]
    pub fn dropped(&self) -> i64 {
        self.dropped
    }

    #[cfg(test)]
    pub fn update_search(&mut self) {
        self.search.update(&self.term, self.dropped, self.version, &egui::Context::default());
    }

    /// Opens a search with its list, for `--demo find` and the tests.
    pub fn find(&mut self, text: &str, is_regex: bool) {
        self.search.open();
        self.search.set(text, is_regex);
        self.search.step(&mut self.term, self.dropped, true);
    }

    #[cfg(test)]
    pub fn resize_for_test(&mut self, columns: usize) {
        self.resize(Size { columns, ..self.size });
    }

    #[cfg(test)]
    pub fn term(&self) -> &Term<impl EventListener + use<>> {
        &self.term
    }

    #[cfg(test)]
    pub fn term_mut(&mut self) -> &mut Term<impl EventListener + use<>> {
        &mut self.term
    }

    /// The visible text.
    #[cfg(test)]
    pub fn text(&self) -> String {
        use alacritty_terminal::index::Line;
        let end = Point::new(Line(self.size.lines as i32 - 1), Column(self.size.columns - 1));
        self.term.bounds_to_string(Point::new(Line(0), Column(0)), end)
    }

    /// Draws the terminal, and returns the bytes the user typed.
    ///
    /// `take_focus` is cleared once the terminal has the keyboard: egui refuses it for a
    /// moment after a dialog closes, so the request may need more than one frame.
    pub fn show(&mut self, ui: &mut egui::Ui, take_focus: &mut bool) -> Vec<u8> {
        // Measured over a run, so that long rows do not drift from the grid.
        let run = ui.painter().layout_no_wrap("M".repeat(100), FONT, theme::TEXT);
        let cell = vec2(run.size().x / 100.0, run.size().y.round());

        self.search.update(&self.term, self.dropped, self.version, ui.ctx());
        self.search.show_list(ui, &mut self.term, self.dropped);
        let area = ui.available_size();
        let size = Size { columns: ((area.x / cell.x) as usize).max(2), lines: ((area.y / cell.y) as usize).max(1) };
        self.resize(size);

        let (rect, response) = ui.allocate_exact_size(area, Sense::click_and_drag());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Terminal, true, "Terminal"));
        if response.has_focus() {
            *take_focus = false;
        }
        if response.clicked() || response.drag_started() || *take_focus {
            response.request_focus();
            ui.ctx().request_repaint();
        }
        let filter = egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
        ui.memory_mut(|m| m.set_focus_lock_filter(response.id, filter));

        self.select(&response, rect, cell);
        let mut out = Vec::new();
        if response.hovered() {
            self.scroll(ui, cell.y, &mut out);
        }
        if response.has_focus() {
            self.keyboard(ui, &mut out);
        }
        if response.secondary_clicked() {
            response.request_focus();
            if !self.copy(ui) {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            }
        }
        if !out.is_empty() {
            self.term.selection = None;
            self.term.scroll_display(Scroll::Bottom);
        }
        self.paint(ui.painter_at(rect), rect.min, cell, response.has_focus());
        *take_focus |= self.search.show(ui, rect, &mut self.term, self.dropped);
        out
    }

    fn select(&mut self, response: &egui::Response, rect: Rect, cell: egui::Vec2) {
        let Some(pointer) = response.interact_pointer_pos() else {
            return;
        };
        let (point, side) = self.locate(pointer, rect, cell);
        let kind = if response.triple_clicked() {
            Some(SelectionType::Lines)
        } else if response.double_clicked() {
            Some(SelectionType::Semantic)
        } else {
            None
        };
        if let Some(kind) = kind {
            self.term.selection = Some(Selection::new(kind, point, side));
        } else if response.clicked() {
            self.term.selection = None;
        } else if response.drag_started_by(egui::PointerButton::Primary) {
            // Start where the button went down, not where the drag was recognized.
            let origin = response.ctx.input(|i| i.pointer.press_origin()).unwrap_or(pointer);
            let (point, side) = self.locate(origin, rect, cell);
            self.term.selection = Some(Selection::new(SelectionType::Simple, point, side));
        }
        if response.dragged_by(egui::PointerButton::Primary) {
            if pointer.y < rect.top() {
                self.term.scroll_display(Scroll::Delta(1));
            } else if pointer.y > rect.bottom() {
                self.term.scroll_display(Scroll::Delta(-1));
            }
            if let Some(selection) = &mut self.term.selection {
                selection.update(point, side);
            }
            response.ctx.request_repaint();
        }
    }

    fn locate(&self, pointer: Pos2, rect: Rect, cell: egui::Vec2) -> (Point, Side) {
        let x = ((pointer.x - rect.left()) / cell.x).max(0.0);
        let y = ((pointer.y - rect.top()) / cell.y).max(0.0);
        let side = if x.fract() < 0.5 { Side::Left } else { Side::Right };
        let column = Column((x as usize).min(self.size.columns - 1));
        let line = (y as usize).min(self.size.lines - 1);
        (viewport_to_point(self.term.grid().display_offset(), Point::new(line, column)), side)
    }

    fn scroll(&mut self, ui: &egui::Ui, line_height: f32, out: &mut Vec<u8>) {
        self.wheel += ui.input(|i| i.smooth_scroll_delta().y) / line_height;
        let lines = self.wheel.trunc();
        self.wheel -= lines;
        if lines == 0.0 {
            return;
        }
        if self.term.mode().contains(TermMode::ALT_SCREEN) {
            // Full-screen programs have no history, so the wheel moves the cursor.
            let key = if lines > 0.0 { Key::ArrowUp } else { Key::ArrowDown };
            for _ in 0..lines.abs() as usize {
                out.extend(keys::encode(key, egui::Modifiers::NONE, *self.term.mode()).unwrap_or_default());
            }
        } else {
            self.term.scroll_display(Scroll::Delta(lines as i32));
        }
    }

    fn copy(&mut self, ui: &egui::Ui) -> bool {
        let text = self.term.selection_to_string().filter(|t| !t.is_empty());
        self.term.selection = None;
        match text {
            Some(text) => {
                ui.ctx().copy_text(text);
                true
            }
            None => false,
        }
    }

    fn keyboard(&mut self, ui: &egui::Ui, out: &mut Vec<u8>) {
        let mode = *self.term.mode();
        for event in ui.input(|i| i.events.clone()) {
            match event {
                egui::Event::Text(text) => out.extend(text.bytes()),
                egui::Event::Ime(egui::ImeEvent::Commit(text)) => out.extend(text.bytes()),
                egui::Event::Paste(text) => out.extend(keys::paste(&text, mode)),
                // With one shortcut for both, it copies when there is a selection and interrupts otherwise.
                egui::Event::Copy => {
                    if !self.copy(ui) && COPY_INTERRUPTS {
                        out.push(0x03);
                    }
                }
                egui::Event::Cut if COPY_INTERRUPTS => out.push(0x18),
                egui::Event::Key { key, pressed: true, modifiers: m, .. } => {
                    let page = self.size.lines as i32;
                    match key {
                        Key::C if m.ctrl && m.shift => drop(self.copy(ui)),
                        Key::V if m.ctrl && m.shift => {
                            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                        }
                        Key::PageUp if m.shift => self.term.scroll_display(Scroll::Delta(page)),
                        Key::PageDown if m.shift => self.term.scroll_display(Scroll::Delta(-page)),
                        _ => out.extend(keys::encode(key, m, mode).unwrap_or_default()),
                    }
                }
                _ => {}
            }
        }
    }

    fn paint(&self, painter: egui::Painter, origin: Pos2, cell: egui::Vec2, focused: bool) {
        let content = self.term.renderable_content();
        let offset = content.display_offset as i32;
        let cursor = content.cursor;
        let show_cursor = cursor.shape != CursorShape::Hidden && content.mode.contains(TermMode::SHOW_CURSOR);
        let position =
            |line: i32, column: usize| origin + vec2(column as f32 * cell.x, (line + offset) as f32 * cell.y);

        let matches = self.search.visible(&self.term);
        let mut run = Run::default();
        for item in content.display_iter {
            let flags = item.flags;
            if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let at_cursor = show_cursor && item.point == cursor.point;
            let mut fg = theme::terminal_color(item.fg, content.colors);
            let mut bg = theme::terminal_color(item.bg, content.colors);
            if flags.contains(Flags::DIM) {
                fg = fg.gamma_multiply(0.7);
            }
            if flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if content.selection.is_some_and(|s| s.contains(item.point)) {
                bg = theme::TEXT_SELECTION;
            }
            let before = matches.partition_point(|m| m.0 <= item.point);
            if let Some((start, _)) = before.checked_sub(1).map(|i| matches[i]).filter(|m| item.point <= m.1) {
                if content.selection.is_some_and(|s| s.start == start) {
                    (fg, bg) = (theme::BG, theme::YELLOW);
                } else {
                    bg = theme::MATCH;
                }
            }
            if at_cursor && focused {
                (fg, bg) = (theme::BG, theme::PINK);
            }
            let width = if flags.contains(Flags::WIDE_CHAR) { 2.0 } else { 1.0 };
            let min = position(item.point.line.0, item.point.column.0);
            let area = Rect::from_min_size(min, vec2(cell.x * width, cell.y));
            if bg != theme::BG {
                painter.rect_filled(area, 0.0, bg);
            }
            if at_cursor && !focused {
                painter.rect_stroke(area, 0.0, Stroke::new(1.0, theme::PINK), StrokeKind::Inside);
            }
            if flags.intersects(Flags::ALL_UNDERLINES) {
                painter.hline(area.x_range(), area.bottom() - 1.5, Stroke::new(1.0, fg));
            }
            if flags.contains(Flags::STRIKEOUT) {
                painter.hline(area.x_range(), area.center().y, Stroke::new(1.0, fg));
            }

            if let Some(arms) = box_arms(item.c).filter(|_| !flags.contains(Flags::HIDDEN)) {
                run.flush(&painter, cell);
                draw_box(&painter, area, arms, fg);
                continue;
            }

            let blank = flags.contains(Flags::HIDDEN) || item.c == ' ' || item.c == '\t';
            let c = if blank { ' ' } else { item.c };
            let continues = run.next == Some((item.point.line.0, item.point.column.0))
                && (blank || (c.is_ascii() && run.color == fg));
            if !continues {
                run.flush(&painter, cell);
                if blank {
                    continue;
                }
                run.start = min;
                run.color = fg;
            }
            run.text.push(c);
            // Glyphs from fallback fonts have other widths, so nothing may follow them.
            run.next = c.is_ascii().then_some((item.point.line.0, item.point.column.0 + 1));
        }
        run.flush(&painter, cell);

        if offset > 0 {
            let height = self.size.lines as f32 * cell.y;
            let total = (self.term.grid().history_size() + self.size.lines) as f32;
            let thumb = (height * self.size.lines as f32 / total).max(24.0);
            let progress = 1.0 - offset as f32 / self.term.grid().history_size() as f32;
            let min = pos2(painter.clip_rect().right() - 4.0, origin.y + (height - thumb) * progress);
            painter.rect_filled(Rect::from_min_size(min, vec2(4.0, thumb)), 2.0, theme::BORDER);
        }
    }
}

/// Which sides of the cell a light box-drawing character reaches: left, right, up, down.
fn box_arms(c: char) -> Option<[bool; 4]> {
    let arms = match c {
        '─' => 0b1100,
        '│' => 0b0011,
        '┌' => 0b0101,
        '┐' => 0b1001,
        '└' => 0b0110,
        '┘' => 0b1010,
        '├' => 0b0111,
        '┤' => 0b1011,
        '┬' => 0b1101,
        '┴' => 0b1110,
        '┼' => 0b1111,
        _ => return None,
    };
    Some([8, 4, 2, 1].map(|bit| arms & bit != 0))
}

/// Drawn as lines, because the font glyphs leave gaps between rows.
fn draw_box(painter: &egui::Painter, area: Rect, [left, right, up, down]: [bool; 4], color: Color32) {
    let stroke = Stroke::new(1.0, color);
    let c = area.center();
    if left || right {
        let from = if left { area.left() } else { c.x };
        let to = if right { area.right() } else { c.x };
        painter.hline(from..=to, c.y, stroke);
    }
    if up || down {
        let from = if up { area.top() } else { c.y };
        let to = if down { area.bottom() } else { c.y };
        painter.vline(c.x, from..=to, stroke);
    }
}

/// Adjacent characters of one color, drawn together.
#[derive(Default)]
struct Run {
    text: String,
    start: Pos2,
    color: Color32,
    next: Option<(i32, usize)>,
}

impl Run {
    fn flush(&mut self, painter: &egui::Painter, cell: egui::Vec2) {
        let text = std::mem::take(&mut self.text);
        self.next = None;
        let text = text.trim_end();
        if !text.is_empty() {
            let middle = self.start + vec2(0.0, cell.y / 2.0);
            painter.text(middle, Align2::LEFT_CENTER, text, FONT, self.color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_lf_starts_a_new_line() {
        let mut terminal = Terminal::new(true);
        terminal.feed(b"one\ntwo\r\nthree");
        assert!(terminal.text().starts_with("one\ntwo\nthree"));
    }

    #[test]
    fn bare_lf_keeps_the_column_in_raw_mode() {
        let mut terminal = Terminal::new(false);
        terminal.feed(b"one\ntwo");
        assert!(terminal.text().starts_with("one\n   two"));
    }
}
