//! Search in the output of a terminal, by text or regular expression.

use std::ops::Range;
use std::time::{Duration, Instant};

use alacritty_terminal::Term;
use alacritty_terminal::event::EventListener;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{
    self, Align, Button, Color32, FontId, Frame, Key, Layout, Margin, Panel, Rect, RichText, ScrollArea, Sense,
    TextEdit, vec2,
};
use regex::{Regex, RegexBuilder};

use crate::theme;
use crate::widgets::{number, quiet};

/// The first and the last cell.
pub type Match = (Point, Point);

/// How often to count again while output keeps coming.
const COUNT_EVERY: Duration = Duration::from_millis(300);
const BAR: egui::Vec2 = vec2(490.0, 46.0);
const LIST_FONT: FontId = FontId::monospace(13.0);
const LIST_ROW: f32 = 22.0;
const CONTEXTS: [u32; 6] = [3, 5, 10, 20, 50, 100];

/// Small letters also match capital ones, unless the search has a capital one too.
fn compile(text: &str, is_regex: bool) -> Result<Option<Regex>, regex::Error> {
    if text.is_empty() {
        return Ok(None);
    }
    let pattern = if is_regex { text.to_owned() } else { regex::escape(text) };
    // In classes such as \S, the letter has another meaning.
    let mut escaped = false;
    let has_capital = text.chars().any(|c| {
        let class = is_regex && escaped;
        escaped = c == '\\' && !escaped;
        c.is_uppercase() && !class
    });
    RegexBuilder::new(&pattern).case_insensitive(!has_capital).build().map(Some)
}

pub fn wraps<T>(term: &Term<T>, line: Line) -> bool {
    term.grid()[line][term.last_column()].flags.contains(Flags::WRAPLINE)
}

/// The first row of the line that a row belongs to.
fn start_of<T>(term: &Term<T>, mut line: Line) -> Line {
    while line > term.topmost_line() && wraps(term, line - 1) {
        line -= 1;
    }
    line
}

/// Reads lines, from the one in the row `line` to the one in the row `last`. Rows that were wrapped to
/// fit are one line. `each` gets the first row, the text, and the cell of every byte of the text.
fn read<T>(term: &Term<T>, line: Line, last: Line, mut each: impl FnMut(Line, &str, &[Point])) {
    let mut line = start_of(term, line);
    let (mut text, mut cells) = (String::new(), Vec::new());
    while line <= last {
        let first = line;
        text.clear();
        cells.clear();
        loop {
            let row = &term.grid()[line];
            for column in 0..term.columns() {
                let cell = &row[Column(column)];
                if !cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    text.push(cell.c);
                    text.extend(cell.zerowidth().into_iter().flatten());
                    cells.resize(text.len(), Point::new(line, Column(column)));
                }
            }
            line += 1;
            if !wraps(term, line - 1) || line > term.bottommost_line() {
                break;
            }
        }
        // The rest of the row is empty, and not part of the line.
        each(first, text.trim_end(), &cells);
    }
}

/// Where a line matches, in bytes.
fn marks(regex: &Regex, text: &str) -> Vec<Range<usize>> {
    regex.find_iter(text).map(|m| m.range()).filter(|m| !m.is_empty()).collect()
}

/// The matches in some lines, in order.
fn find<T>(term: &Term<T>, regex: &Regex, line: Line, last: Line) -> Vec<Match> {
    let mut found = Vec::new();
    read(term, line, last, |_, text, cells| {
        found.extend(marks(regex, text).into_iter().map(|m| (cells[m.start], cells[m.end - 1])));
    });
    found
}

/// A number that a row keeps while the output scrolls. `dropped` rows are no longer in the history.
fn number_of<T>(term: &Term<T>, dropped: i64, line: Line) -> i64 {
    dropped + i64::from((line - term.topmost_line()).0)
}

fn row_of<T>(term: &Term<T>, dropped: i64, number: i64) -> Option<Line> {
    let row = i32::try_from(number - dropped).ok().filter(|row| (0..term.total_lines() as i32).contains(row));
    row.map(|row| term.topmost_line() + row)
}

/// How many lines come before a row. Rows change with the width of the terminal, and lines do not.
fn lines_above<T>(term: &Term<T>, line: Line) -> usize {
    (term.topmost_line().0..line.0).filter(|row| !wraps(term, Line(*row))).count()
}

fn row_after<T>(term: &Term<T>, lines: usize) -> Line {
    let mut ends = (term.topmost_line().0..term.bottommost_line().0).filter(|row| !wraps(term, Line(*row)));
    match lines.checked_sub(1) {
        Some(n) => ends.nth(n).map_or(term.bottommost_line(), |row| Line(row + 1)),
        None => term.topmost_line(),
    }
}

/// A line to show, with its matches.
#[derive(Clone, Debug, PartialEq)]
struct Shown {
    number: i64,
    text: String,
    marks: Vec<Range<usize>>,
}

impl Shown {
    /// The part of a long line around its first match.
    fn excerpt(number: i64, text: &str, marks: Vec<Range<usize>>) -> Self {
        const BEFORE: usize = 100;
        const LONGEST: usize = 500;
        if text.len() <= LONGEST {
            return Self { number, text: text.into(), marks };
        }
        let first = marks.first().map_or(0, |m| m.start);
        let from = if first > BEFORE { text.floor_char_boundary(first - BEFORE / 2) } else { 0 };
        let to = text.floor_char_boundary((from + LONGEST).min(text.len()));
        let dots = if from > 0 { "..." } else { "" };
        let marks = marks.iter().filter(|m| m.start < to);
        let marks = marks.map(|m| m.start - from + dots.len()..m.end.min(to) - from + dots.len()).collect();
        Self { number, text: format!("{dots}{}", &text[from..to]), marks }
    }

    fn layout(&self, color: Color32) -> LayoutJob {
        let mut job = LayoutJob::default();
        let format = |background| TextFormat { font_id: LIST_FONT, color, background, ..Default::default() };
        let mut done = 0;
        for mark in &self.marks {
            job.append(&self.text[done..mark.start], 0.0, format(Color32::TRANSPARENT));
            job.append(&self.text[mark.clone()], 0.0, format(theme::MATCH));
            done = mark.end;
        }
        job.append(&self.text[done..], 0.0, format(Color32::TRANSPARENT));
        job
    }
}

pub struct Search {
    open: bool,
    text: String,
    is_regex: bool,
    query: Result<Option<Regex>, regex::Error>,
    /// Gives the keyboard to the field as soon as possible.
    focus: bool,
    count: usize,
    /// The position of the selected match, from the top.
    current: Option<usize>,
    /// The output that was counted, and when.
    counted: Option<(u64, Instant)>,
    /// Whether the list of matching lines is shown, and what is in it.
    list: bool,
    lines: Vec<Shown>,
    /// The number of the line with the selected match.
    chosen: Option<i64>,
    /// Scrolls the list to the chosen line.
    reveal: bool,
    /// Whether to show the lines around the chosen one, how many on each side, and which line it was last scrolled to.
    around: bool,
    context: u32,
    centered: Option<(i64, u32)>,
}

impl Default for Search {
    fn default() -> Self {
        Self {
            open: false,
            text: String::new(),
            is_regex: false,
            query: Ok(None),
            focus: false,
            count: 0,
            current: None,
            counted: None,
            list: false,
            lines: Vec::new(),
            chosen: None,
            reveal: false,
            around: false,
            context: 5,
            centered: None,
        }
    }
}

pub fn field_id() -> egui::Id {
    egui::Id::unique("search-field")
}

impl Search {
    pub fn open(&mut self) {
        self.open = true;
        self.focus = true;
    }

    pub fn set(&mut self, text: &str, is_regex: bool) {
        self.text = text.into();
        self.is_regex = is_regex;
        self.query = compile(text, is_regex);
        self.counted = None;
        self.list = true;
        self.around = true;
    }

    pub fn shows_list(&self) -> bool {
        self.open && self.list
    }

    /// Runs what changes the width of the terminal, and finds the chosen line again.
    pub fn keep_chosen<T>(&mut self, term: &mut Term<T>, dropped: i64, resize: impl FnOnce(&mut Term<T>)) {
        let line = self.chosen.and_then(|number| row_of(term, dropped, number)).map(|row| lines_above(term, row));
        resize(term);
        self.chosen = line.map(|line| number_of(term, dropped, row_after(term, line)));
        self.counted = None;
    }

    fn regex(&self) -> Option<&Regex> {
        self.query.as_ref().ok()?.as_ref().filter(|_| self.open)
    }

    /// The matches on the screen.
    pub fn visible<T>(&self, term: &Term<T>) -> Vec<Match> {
        let Some(regex) = self.regex() else { return Vec::new() };
        let first = Line(-(term.grid().display_offset() as i32));
        find(term, regex, first, first + term.screen_lines() - 1)
    }

    fn all<T>(&self, term: &Term<T>) -> Vec<Match> {
        self.regex().map_or(Vec::new(), |regex| find(term, regex, term.topmost_line(), term.bottommost_line()))
    }

    /// Selects the next match towards older or newer output, and starts over after the last one.
    pub fn step<T: EventListener>(&mut self, term: &mut Term<T>, dropped: i64, older: bool) {
        let found = self.all(term);
        self.count = found.len();
        self.current = None;
        self.chosen = None;
        if found.is_empty() {
            return;
        }
        let height = term.screen_lines() as i32;
        let below = Point::new(Line(height - term.grid().display_offset() as i32), Column(0));
        let selected = term.selection.as_ref().and_then(|s| s.to_range(term));
        let from = selected.map_or(below, |s| s.start);
        let index = if older {
            found.partition_point(|m| m.0 < from).checked_sub(1).unwrap_or(found.len() - 1)
        } else {
            found.partition_point(|m| m.0 <= from) % found.len()
        };
        self.current = Some(index);
        self.reveal = true;
        self.select(term, dropped, found[index]);
    }

    /// Selects a match in the terminal, and shows it.
    fn select<T: EventListener>(&mut self, term: &mut Term<T>, dropped: i64, (start, end): Match) {
        self.chosen = Some(number_of(term, dropped, start_of(term, start.line)));
        let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
        selection.update(end, Side::Right);
        term.selection = Some(selection);
        // The first rows can be under the bar.
        let height = term.screen_lines() as i32;
        let row = start.line.0 + term.grid().display_offset() as i32;
        if !(2..height).contains(&row) {
            term.scroll_display(Scroll::Delta(height / 2 - row));
        }
    }

    /// Counts the matches again if there is new output, but not too often. `version` changes with the output.
    pub fn update<T>(&mut self, term: &Term<T>, dropped: i64, version: u64, ctx: &egui::Context) {
        if !self.open {
            return;
        }
        if let Some((counted, when)) = self.counted {
            if counted == version {
                return;
            }
            if when.elapsed() < COUNT_EVERY {
                return ctx.request_repaint_after(COUNT_EVERY);
            }
        }
        let (mut count, mut current, mut lines) = (0, None, Vec::new());
        let selected = term.selection.as_ref().and_then(|s| s.to_range(term)).map(|s| s.start);
        if let Some(regex) = self.regex() {
            read(term, term.topmost_line(), term.bottommost_line(), |line, text, cells| {
                let marks = marks(regex, text);
                if marks.is_empty() {
                    return;
                }
                let position = marks.iter().position(|m| Some(cells[m.start]) == selected);
                current = current.or(position.map(|i| count + i));
                count += marks.len();
                if self.list {
                    lines.push(Shown::excerpt(number_of(term, dropped, line), text, marks));
                }
            });
        }
        (self.count, self.current, self.lines) = (count, current, lines);
        self.counted = Some((version, Instant::now()));
    }

    /// Draws the list of matching lines below the terminal, with the lines around the chosen one beside it.
    pub fn show_list<T: EventListener>(&mut self, ui: &mut egui::Ui, term: &mut Term<T>, dropped: i64) {
        if !self.shows_list() {
            return;
        }
        let height = ui.available_height();
        let frame = Frame::new().fill(theme::PANEL).corner_radius(8).inner_margin(Margin::same(8));
        let panel = Panel::bottom("find-list").resizable(true).default_size(height * 0.45);
        panel.size_range(100.0..=(height * 0.8).max(100.0)).frame(frame).show(ui, |ui| {
            if self.around {
                let width = ui.available_width();
                let panel = Panel::right("find-around").resizable(true).default_size(width * 0.5);
                let frame = Frame::new().inner_margin(Margin { left: 12, ..Margin::ZERO });
                let panel = panel.size_range(200.0..=(width - 150.0).max(200.0)).frame(frame);
                panel.show(ui, |ui| self.show_around(ui, term, dropped));
            }
            egui::CentralPanel::default().frame(Frame::new()).show(ui, |ui| {
                if let Some(number) = self.show_lines(ui) {
                    self.around = true;
                    let found = self.regex().zip(row_of(term, dropped, number));
                    // It may have left the history since the list was made.
                    if let Some(found) = found.and_then(|(regex, row)| find(term, regex, row, row).first().copied()) {
                        self.select(term, dropped, found);
                        self.counted = None;
                    }
                }
            });
        });
    }

    /// Returns the line that was clicked.
    fn show_lines(&mut self, ui: &mut egui::Ui) -> Option<i64> {
        if self.lines.is_empty() {
            ui.label(RichText::new("The lines that match appear here").small().color(theme::MUTED));
            return None;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = ScrollArea::vertical().id_salt("find-lines").auto_shrink(false).stick_to_bottom(true);
        if std::mem::take(&mut self.reveal) {
            if let Some(i) = self.lines.iter().position(|l| Some(l.number) == self.chosen) {
                area = area.vertical_scroll_offset((i as f32 + 0.5) * LIST_ROW - ui.available_height() / 2.0);
            }
        }
        let mut clicked = None;
        area.show_rows(ui, LIST_ROW, self.lines.len(), |ui, rows| {
            for line in &self.lines[rows] {
                let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), LIST_ROW), Sense::click());
                let chosen = self.chosen == Some(line.number);
                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, chosen, &line.text));
                if chosen || response.hovered() || response.has_focus() {
                    let fill = if chosen { theme::SELECTED } else { theme::CONTROL };
                    ui.painter().rect_filled(rect, 4.0, fill);
                }
                let galley = ui.painter().layout_job(line.layout(theme::TEXT));
                let position = rect.left_center() + vec2(8.0, -galley.size().y / 2.0);
                ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).galley(position, galley, theme::TEXT);
                if response.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    clicked = Some(line.number);
                }
            }
        });
        clicked
    }

    /// The lines around the chosen one, and which of them it is.
    fn lines_around<T>(&self, term: &Term<T>, dropped: i64) -> Option<(Vec<Shown>, usize)> {
        let row = start_of(term, row_of(term, dropped, self.chosen?)?);
        let mut first = row;
        for _ in 0..self.context {
            if first > term.topmost_line() {
                first = start_of(term, first - 1);
            }
        }
        let mut lines = Vec::new();
        let mut index = 0;
        let mut last = row;
        for _ in 0..=self.context {
            while last < term.bottommost_line() && wraps(term, last) {
                last += 1;
            }
            last += 1;
        }
        read(term, first, term.bottommost_line().min(last - 1i32), |line, text, _| {
            if line == row {
                index = lines.len();
            }
            let marks = self.regex().map_or(Vec::new(), |regex| marks(regex, text));
            lines.push(Shown { number: number_of(term, dropped, line), text: text.into(), marks });
        });
        // The screen can be empty below the output.
        while lines.len() > index + 1 && lines.last().is_some_and(|l| l.text.is_empty()) {
            lines.pop();
        }
        Some((lines, index))
    }

    #[cfg(test)]
    pub fn context_for_test<T>(&self, term: &Term<T>, dropped: i64) -> Option<Vec<String>> {
        Some(self.lines_around(term, dropped)?.0.into_iter().map(|l| l.text).collect())
    }

    fn show_around<T>(&mut self, ui: &mut egui::Ui, term: &Term<T>, dropped: i64) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Lines before and after").small().color(theme::MUTED));
            ui.allocate_ui(vec2(76.0, 34.0), |ui| number(ui, "find-context", &mut self.context, &CONTEXTS, ""));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(quiet("×")).on_hover_text("Close this view").clicked() {
                    self.around = false;
                }
            });
        });
        let Some((lines, index)) = self.lines_around(term, dropped) else {
            let note = if self.chosen.is_some() { "This line left the history" } else { "Choose a line in the list" };
            ui.label(RichText::new(note).small().color(theme::MUTED));
            return;
        };
        ui.spacing_mut().item_spacing.y = 2.0;
        let center = self.chosen.map(|number| (number, self.context));
        ScrollArea::both().id_salt("find-around-lines").auto_shrink(false).show(ui, |ui| {
            for (i, line) in lines.iter().enumerate() {
                let color = if i == index { theme::TEXT } else { theme::MUTED };
                let background = ui.painter().add(egui::Shape::Noop);
                let label = ui.add(egui::Label::new(line.layout(color)).extend().selectable(true));
                if i == index {
                    let row = egui::Rect::from_x_y_ranges(ui.clip_rect().x_range(), label.rect.y_range());
                    ui.painter().set(background, egui::Shape::rect_filled(row, 4.0, theme::SELECTED));
                    if self.centered != center {
                        // Only up and down: the start of the lines stays in view.
                        let row = label.rect.with_max_x(label.rect.left());
                        ui.scroll_to_rect(row, Some(Align::Center));
                    }
                }
            }
        });
        self.centered = center;
    }

    /// Draws the bar over the terminal. Returns whether it was closed.
    pub fn show<T: EventListener>(&mut self, ui: &mut egui::Ui, area: Rect, term: &mut Term<T>, dropped: i64) -> bool {
        if !self.open {
            return false;
        }
        let size = BAR.min(area.size());
        let bar = Rect::from_min_size(area.right_top() - vec2(size.x, 0.0), size);
        // Clicks between the buttons must not reach the terminal.
        ui.interact(bar, ui.scope_id().with("search-bar"), Sense::click_and_drag());
        let mut step = None;
        let mut close = false;
        ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| {
            let frame = Frame::new().fill(theme::DIALOG).corner_radius(10).inner_margin(Margin::same(6));
            frame.show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.spacing_mut().button_padding.x = 8.0;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    close = ui.add(quiet("×")).on_hover_text("Close (Esc)").clicked();
                    if ui.add(quiet("↓")).on_hover_text("Newer (Shift+Enter)").clicked() {
                        step = Some(false);
                    }
                    if ui.add(quiet("↑")).on_hover_text("Older (Enter)").clicked() {
                        step = Some(true);
                    }
                    let toggle = |ui: &mut egui::Ui, on: bool, text: RichText| {
                        let color = if on { theme::PINK } else { theme::MUTED };
                        let fill = if on { theme::SELECTED } else { Color32::TRANSPARENT };
                        ui.add(Button::new(text.color(color)).fill(fill))
                    };
                    let list = toggle(ui, self.list, RichText::new("List"));
                    if list.on_hover_text("Show the lines that match below").clicked() {
                        self.list = !self.list;
                        self.reveal = true;
                        self.counted = None;
                    }
                    let toggle = toggle(ui, self.is_regex, RichText::new(".*").monospace());
                    toggle.widget_info(|| {
                        egui::WidgetInfo::selected(egui::Role::Button, true, self.is_regex, "Regular expression")
                    });
                    let mut changed = false;
                    if toggle.on_hover_text("Regular expression").clicked() {
                        self.is_regex = !self.is_regex;
                        self.focus = true;
                        changed = true;
                    }
                    let (note, color) = match (&self.query, self.count, self.current) {
                        (Err(_), ..) => ("Invalid regex".into(), theme::YELLOW),
                        (Ok(None), ..) => (String::new(), theme::MUTED),
                        (_, 0, _) => ("No results".into(), theme::YELLOW),
                        (_, count, Some(i)) => (format!("{} of {count}", i + 1), theme::MUTED),
                        (_, count, None) => (format!("{count} found"), theme::MUTED),
                    };
                    ui.label(RichText::new(note).small().color(color));
                    let field = TextEdit::singleline(&mut self.text)
                        .id(field_id())
                        .hint_text("Find")
                        .margin(Margin::symmetric(10, 8))
                        .desired_width(f32::INFINITY);
                    let output = field.show(ui);
                    let field = output.response.response;
                    let field = field.on_hover_text("Capital letters matter only if you write some");
                    changed |= field.changed();
                    if self.focus {
                        // Selected, so that typing starts a new search.
                        let end = egui::text::CCursor::new(self.text.chars().count());
                        let all = egui::text::CCursorRange::two(egui::text::CCursor::new(0), end);
                        let mut state = output.state;
                        state.cursor.set_char_range(Some(all));
                        state.store(ui.ctx(), field_id());
                        field.request_focus();
                        self.focus = !field.has_focus();
                    }
                    if field.has_focus() || field.lost_focus() {
                        let (enter, shift, escape) =
                            ui.input(|i| (i.key_pressed(Key::Enter), i.modifiers.shift, i.key_pressed(Key::Escape)));
                        if enter {
                            step = Some(!shift);
                            field.request_focus();
                        }
                        close |= escape;
                    }
                    if changed {
                        self.query = compile(&self.text, self.is_regex);
                        self.count = 0;
                        self.counted = None;
                        term.selection = None;
                        step = Some(true);
                    }
                });
            });
        });
        if let Some(older) = step {
            self.step(term, dropped, older);
            // The bar was drawn with the old position.
            ui.ctx().request_repaint();
        }
        if close {
            self.open = false;
            self.counted = None;
        }
        close
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::Terminal;

    fn found(output: &str, text: &str, is_regex: bool) -> Vec<String> {
        let mut terminal = Terminal::new(true);
        terminal.feed(output.as_bytes());
        let search = Search { open: true, query: compile(text, is_regex), ..Default::default() };
        let matches = search.all(terminal.term());
        matches.into_iter().map(|(a, b)| terminal.term().bounds_to_string(a, b)).collect()
    }

    #[test]
    fn text_is_taken_literally() {
        assert_eq!(found("a.b axb\n[W] (1)", "a.b", false), ["a.b"]);
        assert_eq!(found("a.b axb\n[W] (1)", "[w] (", false), ["[W] ("]);
        assert_eq!(found("anything", "", false), [""; 0]);
    }

    #[test]
    fn capital_letters_matter_when_written() {
        assert_eq!(found("Error error ERROR", "error", false).len(), 3);
        assert_eq!(found("Error error ERROR", "Error", false), ["Error"]);
        assert_eq!(found("Error x", r"e\S+", true), ["Error"]);
    }

    #[test]
    fn regexes_see_real_lines() {
        let output = "[E] sensor 1: failed\n[I] ok, not failed yet\n[E] sensor 22: failed\n";
        assert_eq!(found(output, r"^\[E\].*", true), ["[E] sensor 1: failed", "[E] sensor 22: failed"]);
        assert_eq!(found(output, r"\d+: failed$", true), ["1: failed", "22: failed"]);
        assert_eq!(found("aaa\n\nb", "x*", true), [""; 0]);
        assert!(compile("(", true).is_err() && compile("(", false).is_ok());
    }

    #[test]
    fn wrapped_lines_and_wide_characters_are_found() {
        let long = format!("{}needle{}", "-".repeat(77), "-".repeat(200));
        assert_eq!(found(&long, "needle", false), ["needle"]);
        assert_eq!(found(&long, "^-+needle-+$", true).len(), 1);
        assert_eq!(found("温度 23 °C è ok", "度 23 °c È", true), [""; 0]);
        assert_eq!(found("温度 23 °C è ok", "度 23 °C è", false), ["度 23 °C è"]);
    }

    #[test]
    fn steps_go_through_the_history_and_start_over() {
        let mut terminal = Terminal::new(true);
        for i in 0..500 {
            terminal.feed(format!("line {i}{}\n", if i % 100 == 7 { " here" } else { "" }).as_bytes());
        }
        let mut search = Search { open: true, query: compile("line .* here", true), ..Default::default() };
        let mut go = |older| {
            search.step(terminal.term_mut(), 0, older);
            let term = terminal.term();
            let start = term.selection.as_ref().unwrap().to_range(term).unwrap().start;
            let row = start.line.0 + term.grid().display_offset() as i32;
            assert!((0..24).contains(&row), "not on the screen: {row}");
            (search.current.unwrap(), term.selection_to_string().unwrap())
        };
        assert_eq!(go(true), (4, "line 407 here".into()));
        assert_eq!(go(true), (3, "line 307 here".into()));
        assert_eq!(go(false), (4, "line 407 here".into()));
        assert_eq!(go(false), (0, "line 7 here".into()));
        assert_eq!(go(true), (4, "line 407 here".into()));
    }

    /// The chosen line and the ones around it.
    fn around(terminal: &Terminal) -> Option<(Vec<String>, String)> {
        let (lines, index) = terminal.search.lines_around(terminal.term(), terminal.dropped())?;
        let chosen = lines[index].text.clone();
        Some((lines.into_iter().map(|l| l.text).collect(), chosen))
    }

    #[test]
    fn the_list_has_only_the_lines_that_match() {
        let mut terminal = Terminal::new(true);
        terminal.feed(b"[I] ok\n[E] bad bad\n[I] ok\n[E] worse\n");
        terminal.find("bad|worse", true);
        terminal.update_search();
        let lines: Vec<_> = terminal.search.lines.iter().map(|l| (l.number, l.text.as_str(), l.marks.len())).collect();
        assert_eq!(lines, [(1, "[E] bad bad", 2), (3, "[E] worse", 1)]);
        assert_eq!(terminal.search.count, 3);
    }

    #[test]
    fn long_lines_are_cut_around_the_match() {
        let text = format!("{}here{}", "è".repeat(400), "-".repeat(900));
        let shown = Shown::excerpt(0, &text, std::iter::once(800..804).collect());
        assert!(shown.text.starts_with("...è") && shown.text.len() <= 510, "{}", shown.text.len());
        assert_eq!(&shown.text[shown.marks[0].clone()], "here");
    }

    #[test]
    fn the_context_follows_its_line() {
        let mut terminal = Terminal::new(true);
        let line = |i: usize| format!("{i} {}", "x".repeat(100));
        let feed = |terminal: &mut Terminal, range: Range<usize>| {
            for i in range {
                terminal.feed(format!("{}\n", line(i)).as_bytes());
            }
        };
        feed(&mut terminal, 0..51);
        terminal.find("^50 ", true);
        terminal.search.context = 3;
        let expected = |range: Range<usize>| Some((range.map(line).collect::<Vec<_>>(), line(50)));
        assert_eq!(around(&terminal), expected(47..51));
        // What comes later is added.
        feed(&mut terminal, 51..100);
        assert_eq!(around(&terminal), expected(47..54));
        for columns in [60, 200, 33] {
            terminal.resize_for_test(columns);
            assert_eq!(around(&terminal), expected(47..54), "{columns} columns");
        }
        // Every line takes several rows, so the history fills up more than once.
        terminal.resize_for_test(120);
        feed(&mut terminal, 100..19_000);
        assert_eq!(around(&terminal), expected(47..54));
        feed(&mut terminal, 19_000..30_000);
        assert_eq!(around(&terminal), None);
    }

    /// Run with `cargo test --release -- --ignored --nocapture full_history`.
    #[test]
    #[ignore = "a measure"]
    fn full_history_time() {
        let mut terminal = Terminal::new(true);
        for i in 0..21_000 {
            terminal.feed(format!("[I] {i} radio: registered, signal at -71 dBm, all good\n").as_bytes());
        }
        let search = Search { open: true, query: compile(r"\d+ radio", true), ..Default::default() };
        let start = Instant::now();
        let count = search.all(terminal.term()).len();
        println!("{count} matches in {:?}", start.elapsed());
        terminal.find(r"\d+ radio", true);
        let start = Instant::now();
        terminal.update_search();
        println!("{} matches listed in {:?}", terminal.search.lines.len(), start.elapsed());
    }
}
