//! The table of a Modbus session, and the traffic below it.

use std::sync::Mutex;

use eframe::egui::{self, Align, Button, Frame, Key, Layout, Margin, Panel as Side, RichText, TextEdit, vec2};

use super::protocol::{Action, Request};
use super::{Block, FORMATS, INTERVALS, ModbusConfig, REGISTERS, Registers, Shared, Table, WORD_ORDERS};
use crate::terminal::Terminal;
use crate::theme;
use crate::widgets::{arrow, choice, number, quiet};

const ROW: f32 = 28.0;
const ADDRESS_WIDTH: f32 = 90.0;
const VALUE_WIDTH: f32 = 200.0;
/// Two rows of settings and a few values.
const TABLE_HEIGHT: f32 = 320.0;

/// What a session shows. Only the values are shared with the worker.
pub struct Panel {
    table: Shared,
    /// The address being written, what was typed, and whether the field is new.
    editing: Option<(u16, String, bool)>,
    traffic: bool,
}

impl Panel {
    pub fn new(config: &ModbusConfig) -> Self {
        Self { table: Table::shared(config), editing: None, traffic: false }
    }

    /// Forgets the values, for a new connection.
    pub fn restart(&mut self, config: &ModbusConfig) -> Shared {
        self.table = Table::shared(config);
        self.editing = None;
        self.table.clone()
    }

    pub fn apply(&mut self, config: &ModbusConfig) {
        self.table.lock().unwrap().apply(config);
        self.editing = None;
    }

    pub fn open_traffic(&mut self) {
        self.traffic = true;
    }

    #[cfg(test)]
    pub fn values(&self) -> Option<Vec<u16>> {
        self.table.lock().unwrap().values.as_ref().map(|(_, values)| values.clone())
    }

    #[cfg(test)]
    pub fn edit(&mut self, address: u16) {
        self.editing = Some((address, String::new(), true));
    }

    /// Draws the session, and returns its settings as the user changed them.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        config: &ModbusConfig,
        connected: bool,
        terminal: &Mutex<Terminal>,
    ) -> ModbusConfig {
        let mut config = config.clone();
        let old = config.clone();
        if self.traffic {
            // The list of a search needs room too.
            let smallest = if terminal.lock().unwrap().search.shows_list() { 320.0 } else { 60.0 };
            // In a low section, the table comes first.
            let largest = (ui.available_height() - TABLE_HEIGHT - 40.0).clamp(smallest, 400.0);
            Side::bottom("traffic")
                .resizable(true)
                .default_size(180.0)
                .size_range(smallest..=largest)
                .frame(Frame::new())
                .show(ui, |ui| {
                    // There is nothing to type, so what it returns is not used.
                    terminal.lock().unwrap().show(ui, &mut false);
                });
        }
        Side::bottom("traffic-header").show_separator_line(false).frame(Frame::new()).show(ui, |ui| {
            let button = ui.add(quiet("     Traffic"));
            arrow(ui.painter(), button.rect.left_center() + vec2(14.0, 0.0), self.traffic, theme::MUTED);
            if button.on_hover_text("The bytes sent and received").clicked() {
                self.traffic = !self.traffic;
            }
        });
        egui::CentralPanel::default().frame(Frame::new()).show(ui, |ui| {
            // Without room for the settings and some rows, everything scrolls.
            let size = vec2(ui.available_width(), ui.available_height().max(TABLE_HEIGHT));
            egui::ScrollArea::vertical().id_salt("low").auto_shrink(false).show(ui, |ui| {
                ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
                    controls(ui, &mut config);
                    self.state(ui, connected);
                    // The table still belongs to the settings that were not applied yet.
                    self.rows(ui, &old, connected);
                });
            });
        });
        config
    }

    fn state(&self, ui: &mut egui::Ui, connected: bool) {
        let table = self.table.lock().unwrap();
        let (text, color) = match table.write_error.as_ref().or(table.read_error.as_ref()) {
            Some(error) => (error.clone(), theme::YELLOW),
            None if connected && table.values.is_some() => {
                (format!("Answered in {} ms", table.latency.as_millis()), theme::MUTED)
            }
            None => (String::new(), theme::MUTED),
        };
        ui.horizontal(|ui| {
            ui.set_height(20.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if table.errors > 0 {
                    let errors = if table.errors == 1 { "1 error".into() } else { format!("{} errors", table.errors) };
                    ui.label(RichText::new(errors).small().color(theme::MUTED));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(text).small().color(color)).truncate());
                });
            });
        });
    }

    fn rows(&mut self, ui: &mut egui::Ui, config: &ModbusConfig, connected: bool) {
        let block = config.block;
        let bits = block.registers.is_bits();
        let width = if bits { 1 } else { config.format.width() };
        let (values, fresh) = {
            let table = self.table.lock().unwrap();
            // Values of another block would be shown at the wrong addresses.
            let values = table.values.as_ref().filter(|(of, _)| *of == block).map(|(_, values)| values.clone());
            (values, connected && table.read_error.is_none())
        };
        let cell = |ui: &mut egui::Ui, width: f32, text: RichText| {
            ui.allocate_ui_with_layout(vec2(width, ROW), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(width);
                ui.label(text);
            });
        };
        ui.horizontal(|ui| {
            let title = |text: &str| RichText::new(text).small().color(theme::MUTED);
            cell(ui, ADDRESS_WIDTH, title("Address"));
            ui.add_space(8.0);
            cell(ui, VALUE_WIDTH, title("Value"));
            if !bits {
                cell(ui, 120.0, title("Hex"));
            }
        });
        let total = usize::from(block.count).div_ceil(width);
        ui.spacing_mut().item_spacing.y = 0.0;
        ui.spacing_mut().interact_size.y = ROW;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(ui, ROW, total, |ui, range| {
            for row in range {
                let first = row * width;
                let address = block.start + first as u16;
                let words = values.as_ref().map(|v| &v[first..(first + width).min(v.len())]);
                let text = match words {
                    Some([bit]) if bits => Some(bit.to_string()),
                    Some(words) => config.format.show(words, config.word_order),
                    None => None,
                };
                ui.horizontal(|ui| {
                    ui.set_height(ROW);
                    cell(ui, ADDRESS_WIDTH, RichText::new(address.to_string()).monospace().color(theme::MUTED));
                    ui.add_space(8.0);
                    let color = if fresh { theme::TEXT } else { theme::MUTED };
                    if self.editing.as_ref().is_some_and(|(a, ..)| *a == address) {
                        self.edit_value(ui, config, connected);
                    } else {
                        let shown = RichText::new(text.as_deref().unwrap_or("-")).monospace().color(color);
                        if block.registers.writable() && connected && text.is_some() {
                            let button = Button::new((shown, egui::Atom::grow())).fill(egui::Color32::TRANSPARENT);
                            // Lines up with the title, as if it had no frame.
                            let button = button.min_size(vec2(VALUE_WIDTH, ROW));
                            let response = ui.scope(|ui| {
                                ui.spacing_mut().button_padding = vec2(0.0, 0.0);
                                ui.add(button)
                            });
                            let response = response.inner.on_hover_cursor(egui::CursorIcon::Text);
                            if response.on_hover_text("Click to write").clicked() {
                                self.editing = Some((address, text.unwrap_or_default(), true));
                            }
                        } else {
                            cell(ui, VALUE_WIDTH, shown);
                        }
                    }
                    if let Some(words) = words.filter(|_| !bits) {
                        let hex: Vec<_> = words.iter().map(|w| format!("0x{w:04X}")).collect();
                        ui.label(RichText::new(hex.join(" ")).monospace().color(theme::MUTED));
                    }
                });
            }
        });
    }

    /// The field that replaces a value. Only Enter writes.
    fn edit_value(&mut self, ui: &mut egui::Ui, config: &ModbusConfig, connected: bool) {
        let Some((address, text, new)) = &mut self.editing else { return };
        let action = |text: &str| {
            if config.block.registers == Registers::Coils {
                match text.trim() {
                    "0" => Some(Action::WriteCoil(false)),
                    "1" => Some(Action::WriteCoil(true)),
                    _ => None,
                }
            } else {
                config.format.parse(text, config.word_order).map(Action::WriteRegisters)
            }
        };
        let color = if action(text).is_some() { theme::TEXT } else { theme::YELLOW };
        let id = ui.scope_id().with("modbus-value");
        let output = TextEdit::singleline(text)
            .id(id)
            .font(egui::TextStyle::Monospace)
            .text_color(color)
            .background_color(theme::CONTROL)
            .margin(Margin::symmetric(6, 4))
            .desired_width(VALUE_WIDTH - 12.0)
            .show(ui);
        let response = output.response.response;
        if *new {
            // Selected, so that typing replaces the value.
            let all = egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(text.chars().count()),
            );
            let mut state = output.state;
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), id);
            response.request_focus();
            *new = false;
            return;
        }
        if response.lost_focus() || !response.has_focus() {
            if response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                let Some(action) = action(text) else {
                    response.request_focus();
                    return;
                };
                if connected {
                    let request = Request { unit: config.block.unit, address: *address, action };
                    self.table.lock().unwrap().writes.push_back(request);
                }
            }
            self.editing = None;
        }
    }
}

fn controls(ui: &mut egui::Ui, config: &mut ModbusConfig) {
    let field = |ui: &mut egui::Ui, width: f32, label: &str, add: &mut dyn FnMut(&mut egui::Ui)| {
        ui.allocate_ui_with_layout(vec2(width, 54.0), Layout::top_down(Align::Min), |ui| {
            ui.set_width(width);
            ui.label(RichText::new(label).small().color(theme::MUTED));
            add(ui);
        });
    };
    let names = |options: &[(_, &str)]| options.iter().map(|(v, n)| (*v, (*n).to_owned())).collect::<Vec<_>>();
    let Block { unit, registers, start, count } = &mut config.block;
    let limit = registers.limit();
    // From the top, so that the labels line up.
    ui.with_layout(Layout::left_to_right(Align::Min).with_main_wrap(true), |ui| {
        field(ui, 52.0, "Unit", &mut |ui| *unit = typed(ui, "unit", (*unit).into(), 0..=255) as u8);
        field(ui, 160.0, "Registers", &mut |ui| choice(ui, "registers", registers, &names(&REGISTERS)));
        field(ui, 76.0, "Start", &mut |ui| *start = typed(ui, "start", (*start).into(), 0..=65535) as u16);
        field(ui, 64.0, "Count", &mut |ui| *count = typed(ui, "count", (*count).into(), 1..=limit) as u16);
        field(ui, 110.0, "Every", &mut |ui| number(ui, "every", &mut config.every_ms, &INTERVALS, " ms"));
        if !registers.is_bits() {
            let formats: Vec<_> = FORMATS.iter().map(|(v, n)| (*v, (*n).to_owned())).collect();
            field(ui, 130.0, "Format", &mut |ui| choice(ui, "format", &mut config.format, &formats));
            if config.format.width() == 2 {
                let orders: Vec<_> = WORD_ORDERS.iter().map(|(v, n)| (*v, (*n).to_owned())).collect();
                field(ui, 150.0, "Word order", &mut |ui| choice(ui, "order", &mut config.word_order, &orders));
            }
        }
    });
    config.block = config.block.shortened();
}

/// A number that changes when the user leaves the field, or presses Enter. Wrong ones are discarded.
fn typed(ui: &mut egui::Ui, name: &str, value: u32, range: std::ops::RangeInclusive<u32>) -> u32 {
    let id = ui.scope_id().with(name);
    let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_else(|| value.to_string());
    let parse = |text: &str| {
        let text = text.trim();
        let number = match text.strip_prefix("0x") {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => text.parse().ok(),
        };
        number.filter(|n| range.contains(n))
    };
    let color = if parse(&text).is_some() { theme::TEXT } else { theme::YELLOW };
    let edit = TextEdit::singleline(&mut text).id(id.with("edit")).text_color(color).margin(Margin::symmetric(10, 8));
    let response = ui.add(edit.background_color(theme::CONTROL).desired_width(f32::INFINITY));
    let response = response.on_hover_text(match name {
        "start" => "Counted from 0, so holding register 40001 is 0. Hexadecimal works too, such as 0x10".into(),
        _ => format!("From {} to {}", range.start(), range.end()),
    });
    if response.lost_focus() {
        ui.data_mut(|d| d.remove::<String>(id));
        if !ui.input(|i| i.key_pressed(Key::Escape)) {
            return parse(&text).unwrap_or(value);
        }
    } else if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(id, text));
    }
    value
}
