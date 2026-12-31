//! Dialogs. Each returns what the user decided, and the app applies it.

use eframe::egui::{self, Align, CornerRadius, Frame, Key, Layout, Margin, RichText};
use serialport::{DataBits, StopBits};

use crate::modbus::{self, ModbusConfig};
use crate::platform;
use crate::rtt::{self, Link, ProbeInfo, RttConfig, Search};
use crate::serial::{self, SerialConfig};
use crate::session::{SavedSession, SessionConfig};
use crate::shell::{self, ShellConfig};
use crate::ssh::config_file::Host;
use crate::ssh::{self, Auth, SshConfig};
use crate::storage;
use crate::theme;
use crate::usb::{FindBy, UsbId};
use crate::widgets::{arrow, choice, help_link, number, primary};

pub type Id = u64;

pub enum Dialog {
    Session(SessionForm),
    /// `rename` is the collection to rename, or `None` for a new one.
    Collection {
        rename: Option<Id>,
        name: String,
    },
    Delete {
        target: Id,
        question: String,
    },
    /// A password or passphrase to connect a session, saved under `name`.
    Secret {
        session: Id,
        name: String,
        label: String,
        message: String,
        text: String,
        remember: bool,
    },
    /// Whether a server seen for the first time is the right one.
    Trust {
        session: Id,
        host: String,
        port: u16,
        fingerprint: String,
        key: String,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Ssh,
    Serial,
    Rtt,
    Modbus,
    Shell,
}

/// The probes found, the kind of link they were listed for, and what it lacks.
type Probes = (Link, Vec<ProbeInfo>, Option<&'static str>);

/// Keeps the settings of every kind, so that switching between them loses nothing.
pub struct SessionForm {
    pub edit: Option<Id>,
    pub group: Id,
    name: String,
    kind: Kind,
    ssh: SshConfig,
    ssh_port: String,
    /// From `~/.ssh/config`.
    pub hosts: Vec<Host>,
    serial: SerialConfig,
    rtt: RttConfig,
    modbus: ModbusConfig,
    shell: ShellConfig,
    shells: Vec<shell::Installed>,
    ports: Vec<serial::PortInfo>,
    probes: Option<Probes>,
    search: TargetSearch,
}

impl SessionForm {
    pub fn new(group: Id) -> Self {
        let ports = serial::available_ports();
        let port = ports.first().map(|p| p.name.clone()).unwrap_or_default();
        Self {
            edit: None,
            group,
            name: String::new(),
            kind: Kind::Serial,
            ssh: SshConfig::default(),
            ssh_port: "22".into(),
            hosts: Vec::new(),
            modbus: ModbusConfig {
                serial: SerialConfig { port: port.clone(), ..ModbusConfig::default().serial },
                ..Default::default()
            },
            serial: SerialConfig { port, ..Default::default() },
            rtt: RttConfig::default(),
            shell: ShellConfig::default(),
            shells: platform::shells(),
            ports,
            probes: None,
            search: TargetSearch::default(),
        }
    }

    pub fn edit(id: Id, group: Id, session: SavedSession) -> Self {
        let mut form = Self { edit: Some(id), ..Self::new(group) };
        form.fill(session);
        form
    }

    /// Starts the form with the settings of a session.
    pub fn fill(&mut self, session: SavedSession) {
        self.name = session.name;
        match session.config {
            SessionConfig::Ssh(config) => {
                self.kind = Kind::Ssh;
                self.ssh_port = config.port.to_string();
                self.ssh = config;
            }
            SessionConfig::Serial(config) => (self.kind, self.serial) = (Kind::Serial, config),
            SessionConfig::Rtt(config) => (self.kind, self.rtt) = (Kind::Rtt, config),
            SessionConfig::Modbus(config) => (self.kind, self.modbus) = (Kind::Modbus, config),
            SessionConfig::Shell(config) => (self.kind, self.shell) = (Kind::Shell, config),
        }
        // Shows the name that the device has now.
        for serial in [&mut self.serial, &mut self.modbus.serial] {
            if let Some(name) = serial.usb.as_ref().and_then(|_| serial.find(&self.ports).ok()) {
                serial.port = name;
            }
        }
    }

    /// The session to save, without the spaces around what was typed.
    pub fn session(&self) -> SavedSession {
        let config = match self.kind {
            Kind::Ssh => SessionConfig::Ssh(self.ssh_config()),
            Kind::Serial => SessionConfig::Serial(self.serial.to_save()),
            Kind::Rtt => {
                let mut c = self.rtt.clone();
                for text in [&mut c.probe, &mut c.target, &mut c.ranges, &mut c.address, &mut c.server] {
                    *text = text.trim().to_owned();
                }
                SessionConfig::Rtt(c)
            }
            Kind::Modbus => {
                let mut c = self.modbus.clone();
                c.server = c.server.trim().to_owned();
                c.serial = c.serial.to_save();
                SessionConfig::Modbus(c)
            }
            Kind::Shell => SessionConfig::Shell(ShellConfig {
                shell: self.shell.shell.clone(),
                folder: self.shell.folder.trim().to_owned(),
            }),
        };
        let name = match self.name.trim() {
            "" => config.default_name(),
            name => name.to_owned(),
        };
        SavedSession { name, config }
    }

    fn ssh_config(&self) -> SshConfig {
        SshConfig {
            host: self.ssh.host.trim().to_owned(),
            // Zero is refused by the check.
            port: self.ssh_port.trim().parse().unwrap_or(0),
            user: self.ssh.user.trim().to_owned(),
            auth: self.ssh.auth,
            key_file: self.ssh.key_file.trim().to_owned(),
        }
    }

    fn check(&self) -> Result<(), String> {
        match self.kind {
            Kind::Ssh => self.ssh_config().check(),
            Kind::Serial => self.serial.check(),
            Kind::Rtt => self.rtt.check(),
            Kind::Modbus => self.modbus.check(),
            Kind::Shell => Ok(()),
        }
    }
}

pub enum Answer {
    None,
    Cancel,
    Accept,
}

pub fn id() -> egui::Id {
    egui::Id::unique("dialog")
}

/// Shows a dialog. `groups` lists the places where a session can be saved.
pub fn show(ctx: &egui::Context, dialog: &mut Dialog, groups: &[(Id, String)]) -> Answer {
    let frame = Frame::new().fill(theme::DIALOG).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(24));
    let mut answer = Answer::None;
    let modal = egui::Modal::new(id()).frame(frame).show(ctx, |ui| {
        ui.set_width(if matches!(dialog, Dialog::Session(_) | Dialog::Trust { .. }) { 440.0 } else { 340.0 });
        let (action, ready) = match dialog {
            Dialog::Session(form) => {
                ui.heading(if form.edit.is_some() { "Edit session" } else { "New session" });
                ui.add_space(12.0);
                session_fields(ui, form, groups);
                let action = if form.edit.is_some() { "Save" } else { "Connect" };
                let problem = form.check().err();
                // The hint for an empty field would only repeat its label.
                let shown = problem.as_deref().filter(|p| !p.starts_with("Enter")).unwrap_or(" ");
                ui.label(RichText::new(shown).small().color(theme::YELLOW));
                (action, problem.is_none())
            }
            Dialog::Collection { rename, name } => {
                ui.heading(if rename.is_some() { "Rename collection" } else { "New collection" });
                ui.add_space(12.0);
                ui.label(RichText::new("Name").small().color(theme::MUTED));
                let edit = text_edit(name).hint_text("e.g. Test bench").desired_width(f32::INFINITY).show(ui).response;
                if ui.memory(|m| m.focused().is_none()) {
                    edit.request_focus();
                }
                let trimmed = name.trim();
                let taken =
                    groups.iter().any(|(id, n)| Some(*id) != *rename && n.to_lowercase() == trimmed.to_lowercase());
                let problem = match storage::check_name(trimmed) {
                    Err(e) => Some(e),
                    Ok(()) if taken => Some("This name is already in use"),
                    Ok(()) => None,
                };
                let (note, color) = match problem {
                    Some(problem) if !trimmed.is_empty() => (problem, theme::YELLOW),
                    _ => ("A group of sessions, saved in a file you can share.", theme::MUTED),
                };
                ui.label(RichText::new(note).small().color(color));
                (if rename.is_some() { "Rename" } else { "Create" }, problem.is_none())
            }
            Dialog::Secret { label, message, text, remember, .. } => {
                ui.heading(message.as_str());
                ui.add_space(12.0);
                ui.label(RichText::new(label.as_str()).small().color(theme::MUTED));
                let edit = text_edit(text).password(true).desired_width(f32::INFINITY).show(ui).response;
                if ui.memory(|m| m.focused().is_none()) {
                    edit.request_focus();
                }
                ui.add_space(4.0);
                ui.checkbox(remember, format!("Remember in {}", platform::SECRET_STORE));
                ("Connect", !text.is_empty())
            }
            Dialog::Trust { host, fingerprint, .. } => {
                ui.heading("New server");
                ui.add_space(8.0);
                ui.label(format!("You are connecting to {host} for the first time."));
                ui.add_space(12.0);
                ui.label(RichText::new("Key fingerprint").small().color(theme::MUTED));
                ui.label(RichText::new(fingerprint.as_str()).monospace().color(theme::PINK));
                ui.add_space(12.0);
                let note = "Trust it if this is the server you expect. You will be warned if the key changes.";
                ui.label(RichText::new(note).small().color(theme::MUTED));
                ("Trust and connect", true)
            }
            Dialog::Delete { question, .. } => {
                ui.heading("Delete");
                ui.add_space(8.0);
                ui.label(question.as_str());
                ("Delete", true)
            }
        };
        ui.add_space(16.0);
        // A fixed height: otherwise the row fills the space of the previous, taller dialog.
        let row = egui::vec2(ui.available_width(), 34.0);
        ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
            // Enter also picks an entry in an open list, which must not close the dialog.
            let enter = ui.input(|i| i.key_pressed(Key::Enter)) && !egui::Popup::is_any_open(ui.ctx());
            let accept =
                ui.add_enabled(ready, if ready { primary(action) } else { egui::Button::new(action) }).clicked();
            let cancel = ui.button("Cancel");
            if cancel.clicked() {
                answer = Answer::Cancel;
            } else if accept || (ready && enter && !cancel.has_focus()) {
                answer = Answer::Accept;
            }
        });
    });
    if matches!(answer, Answer::None) && modal.should_close() {
        answer = Answer::Cancel;
    }
    answer
}

fn text_edit(text: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text).margin(Margin::symmetric(10, 8))
}

const WIDTH: f32 = 212.0;

fn field(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.vertical(|ui| {
        ui.set_width(WIDTH);
        ui.label(RichText::new(label).small().color(theme::MUTED));
        add(ui);
    });
}

/// A text field with a list of suggestions beside it. Returns whether the list was opened.
fn text_or_list(
    ui: &mut egui::Ui,
    text: &mut String,
    hint: &str,
    tooltip: &str,
    list: impl FnOnce(&mut egui::Ui, &mut String),
) -> bool {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        text_edit(text).hint_text(hint).desired_width(WIDTH - 51.0).show(ui);
        let menu = ui.menu_button("      ", |ui| list(ui, text));
        arrow(ui.painter(), menu.response.rect.center(), true, theme::TEXT);
        menu.response.on_hover_text(tooltip).clicked()
    })
    .inner
}

/// A text field with a button beside it to choose a file or a folder.
fn text_or_path(
    ui: &mut egui::Ui,
    text: &mut String,
    hint: &str,
    tooltip: &str,
    pick: impl FnOnce() -> Option<std::path::PathBuf>,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        text_edit(text).hint_text(hint).desired_width(WIDTH - 51.0).show(ui);
        if ui.add_sized([47.0, 34.0], egui::Button::new("...")).on_hover_text(tooltip).clicked() {
            if let Some(path) = pick() {
                *text = path.to_string_lossy().into_owned();
            }
        }
    });
}

fn session_fields(ui: &mut egui::Ui, form: &mut SessionForm, groups: &[(Id, String)]) {
    const KINDS: [(Kind, &str); 5] = [
        (Kind::Ssh, "SSH"),
        (Kind::Serial, "Serial"),
        (Kind::Rtt, "RTT"),
        (Kind::Modbus, "Modbus"),
        (Kind::Shell, "Shell"),
    ];
    ui.columns(KINDS.len(), |columns| {
        for (ui, (kind, name)) in columns.iter_mut().zip(KINDS) {
            let selected = form.kind == kind;
            let color = if selected { theme::PANEL } else { theme::TEXT };
            let fill = if selected { theme::PINK } else { theme::CONTROL };
            let button = egui::Button::new(RichText::new(name).color(color)).fill(fill);
            if ui.add_sized([ui.available_width(), 34.0], button).clicked() {
                form.kind = kind;
            }
        }
    });
    ui.add_space(8.0);
    let grid = |id: &str| egui::Grid::new(id).num_columns(2).spacing([16.0, 12.0]);
    grid("common-form").show(ui, |ui| {
        field(ui, "Name", |ui| {
            text_edit(&mut form.name).hint_text("Optional").desired_width(WIDTH).show(ui);
        });
        field(ui, "Save to", |ui| choice(ui, "group", &mut form.group, groups));
        ui.end_row();
    });
    ui.add_space(6.0);
    let lf = match form.kind {
        Kind::Ssh => {
            grid("ssh-form").show(ui, |ui| ssh_fields(ui, form));
            return;
        }
        Kind::Serial => {
            grid("serial-form").show(ui, |ui| serial_fields(ui, &mut form.serial, &mut form.ports));
            &mut form.serial.lf_is_newline
        }
        Kind::Rtt => {
            if let Some(missing) = form.probes.as_ref().filter(|p| p.0 == form.rtt.link).and_then(|p| p.2) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(missing).small().color(theme::YELLOW));
                    if help_link(ui, missing, true) {
                        // It may be there when the user comes back.
                        form.probes = None;
                    }
                });
                ui.add_space(6.0);
            }
            grid("rtt-form").show(ui, |ui| rtt_fields(ui, &mut form.rtt, &mut form.probes, &mut form.search));
            &mut form.rtt.lf_is_newline
        }
        Kind::Modbus => {
            grid("modbus-form").show(ui, |ui| modbus_fields(ui, &mut form.modbus, &mut form.ports));
            ui.add_space(6.0);
            let note = "Choose which registers to read once the session is open.";
            ui.label(RichText::new(note).small().color(theme::MUTED));
            return;
        }
        Kind::Shell => {
            grid("shell-form").show(ui, |ui| shell_fields(ui, &mut form.shell, &form.shells));
            ui.add_space(6.0);
            let note = "Runs on this PC.";
            ui.label(RichText::new(note).small().color(theme::MUTED));
            return;
        }
    };
    ui.add_space(6.0);
    ui.checkbox(lf, "Treat LF as a new line")
        .on_hover_text("Turn off for programs that send CR and LF separately to move the cursor");
}

fn ssh_fields(ui: &mut egui::Ui, form: &mut SessionForm) {
    let mut picked = None;
    field(ui, "Host", |ui| {
        text_or_list(ui, &mut form.ssh.host, "example.com", "Hosts in .ssh/config", |ui, _| {
            if form.hosts.is_empty() {
                ui.label(RichText::new("No hosts in .ssh/config").color(theme::MUTED));
            }
            egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for host in &form.hosts {
                    let button = ui.add_enabled(!host.needs_jump, egui::Button::new(&host.alias));
                    if button.on_disabled_hover_text("Needs a jump host, which is not supported").clicked() {
                        picked = Some(host.clone());
                    }
                }
            });
        });
    });
    if let Some(host) = picked {
        form.ssh_port = host.config.port.to_string();
        form.ssh = host.config;
        if form.name.trim().is_empty() {
            form.name = host.alias;
        }
    }
    field(ui, "Port", |ui| {
        text_edit(&mut form.ssh_port).hint_text("22").desired_width(WIDTH).show(ui);
    });
    ui.end_row();
    field(ui, "User", |ui| {
        text_edit(&mut form.ssh.user).hint_text("root").desired_width(WIDTH).show(ui);
    });
    field(ui, "Login with", |ui| choice(ui, "auth", &mut form.ssh.auth, &ssh::AUTHS.map(|(v, n)| (v, n.into()))));
    ui.end_row();
    let note = |ui: &mut egui::Ui, text: &str| {
        field(ui, "", |ui| {
            ui.label(RichText::new(text).small().color(theme::MUTED));
        });
    };
    match form.ssh.auth {
        Auth::Password => note(ui, "You enter the password when connecting."),
        Auth::Agent => note(ui, platform::AGENT_NOTE),
        Auth::Key => {
            field(ui, "Key file", |ui| {
                let pick = || rfd::FileDialog::new().pick_file();
                text_or_path(ui, &mut form.ssh.key_file, "Usual keys", "Choose a file", pick);
            });
            note(ui, "Empty for the usual keys in .ssh, such as id_ed25519. PuTTY .ppk files work too.");
        }
    }
    ui.end_row();
}

fn shell_fields(ui: &mut egui::Ui, config: &mut ShellConfig, installed: &[shell::Installed]) {
    let mut options = vec![(String::new(), "Default shell".to_owned())];
    options.extend(installed.iter().map(|s| (s.id.clone(), s.name.clone())));
    // A collection can come from another PC.
    if !options.iter().any(|(id, _)| *id == config.shell) {
        options.push((config.shell.clone(), format!("{} (missing)", config.shell)));
    }
    field(ui, "Shell", |ui| {
        let mut picked = options.iter().position(|(id, _)| *id == config.shell).unwrap_or(0);
        let names: Vec<_> = options.iter().map(|(_, name)| name.clone()).enumerate().collect();
        choice(ui, "shell", &mut picked, &names);
        config.shell = options.swap_remove(picked).0;
    });
    field(ui, "Start in", |ui| {
        let pick = || rfd::FileDialog::new().pick_folder();
        text_or_path(ui, &mut config.folder, "Home folder", "Choose a folder", pick);
    });
    ui.end_row();
}

fn port_field(ui: &mut egui::Ui, config: &mut SerialConfig, ports: &mut Vec<serial::PortInfo>) {
    field(ui, "Port", |ui| {
        let before = config.port.clone();
        let opened = text_or_list(ui, &mut config.port, platform::SERIAL_PORT_HINT, "Available ports", |ui, text| {
            if ports.is_empty() {
                ui.label(RichText::new("No ports found").color(theme::MUTED));
            }
            for port in ports.iter() {
                if ui.button(format!("{}  {}", port.name, port.description)).clicked() {
                    *text = port.name.clone();
                }
            }
        });
        if opened {
            *ports = serial::available_ports();
        }
        if config.port != before {
            // Another port was chosen, so it is another device.
            config.usb = None;
        }
    });
}

/// How to find the port again. Only offers what the chosen port has.
fn find_by_field(ui: &mut egui::Ui, config: &mut SerialConfig, ports: &[serial::PortInfo]) {
    let listed = || ports.iter().find(|p| p.name.eq_ignore_ascii_case(config.port.trim()));
    // A saved model has no serial number, and the device here may have one.
    let usb = config.usb.clone().filter(|usb| usb.serial.is_some());
    let usb = usb.or_else(|| listed()?.usb.clone()).or(config.usb.take());
    let mut options = vec![(FindBy::Name, "Port name".to_owned())];
    if usb.as_ref().is_some_and(|usb| usb.serial.is_some()) {
        options.push((FindBy::Device, "This device".into()));
    }
    if usb.is_some() {
        options.push((FindBy::Model, "This model".into()));
    }
    if !options.iter().any(|(by, _)| *by == config.find_by) {
        config.find_by = FindBy::Name;
    }
    field(ui, "Find by", |ui| {
        let row = ui.scope(|ui| choice(ui, "find-by", &mut config.find_by, &options)).response;
        let hint = match (config.find_by, &usb) {
            (FindBy::Device, Some(UsbId { serial: Some(serial), .. })) => {
                format!("The USB device {serial}, whatever its port name")
            }
            (FindBy::Model, Some(usb)) => format!("Any USB device {usb}, when only one is connected"),
            (_, Some(_)) => "This name, whatever device has it".into(),
            (_, None) => "Only USB devices can be found in other ways".into(),
        };
        row.on_hover_text(hint);
    });
    config.usb = usb.filter(|_| config.find_by != FindBy::Name);
}

/// Any speed can be typed, as only the adapter knows which ones work.
fn baud_rate_field(ui: &mut egui::Ui, config: &mut SerialConfig) {
    field(ui, "Baud rate", |ui| {
        let mut text = if config.baud_rate == 0 { String::new() } else { config.baud_rate.to_string() };
        text_or_list(ui, &mut text, "115200", "Common speeds", |ui, text| {
            egui::Grid::new("baud-rates").spacing([4.0, 4.0]).show(ui, |ui| {
                for row in serial::BAUD_RATES.chunks(3) {
                    for rate in row {
                        let button = egui::Button::selectable(*rate == config.baud_rate, rate.to_string());
                        if ui.add_sized([80.0, 34.0], button).clicked() {
                            *text = rate.to_string();
                        }
                    }
                    ui.end_row();
                }
            });
        });
        config.baud_rate = parse_baud_rate(&text);
    });
}

/// Ignores what is not a digit. Zero when there is nothing left.
fn parse_baud_rate(text: &str) -> u32 {
    text.chars().filter(char::is_ascii_digit).take(8).collect::<String>().parse().unwrap_or(0)
}

fn parity_field(ui: &mut egui::Ui, config: &mut SerialConfig) {
    field(ui, "Parity", |ui| {
        choice(ui, "parity", &mut config.parity, &serial::PARITIES.map(|(v, n)| (v, n.into())));
    });
}

fn stop_bits_field(ui: &mut egui::Ui, config: &mut SerialConfig) {
    field(ui, "Stop bits", |ui| {
        choice(ui, "stop", &mut config.stop_bits, &[(StopBits::One, "1".into()), (StopBits::Two, "2".into())]);
    });
}

fn modbus_fields(ui: &mut egui::Ui, config: &mut ModbusConfig, ports: &mut Vec<serial::PortInfo>) {
    field(ui, "Connection", |ui| {
        choice(ui, "modbus-link", &mut config.link, &modbus::LINKS.map(|(v, n)| (v, n.into())));
    });
    if config.link == modbus::Link::Tcp {
        field(ui, "Server", |ui| {
            text_edit(&mut config.server).hint_text("192.168.1.10:502").desired_width(WIDTH).show(ui);
        });
        ui.end_row();
    } else {
        port_field(ui, &mut config.serial, ports);
        ui.end_row();
        find_by_field(ui, &mut config.serial, ports);
        baud_rate_field(ui, &mut config.serial);
        ui.end_row();
        parity_field(ui, &mut config.serial);
        stop_bits_field(ui, &mut config.serial);
        ui.end_row();
    }
    field(ui, "Wait for answers", |ui| {
        number(ui, "modbus-timeout", &mut config.timeout_ms, &modbus::TIMEOUTS, " ms");
    });
    ui.end_row();
}

fn serial_fields(ui: &mut egui::Ui, config: &mut SerialConfig, ports: &mut Vec<serial::PortInfo>) {
    port_field(ui, config, ports);
    find_by_field(ui, config, ports);
    ui.end_row();
    baud_rate_field(ui, config);
    field(ui, "Data bits", |ui| {
        choice(ui, "data", &mut config.data_bits, &[(DataBits::Eight, "8".into()), (DataBits::Seven, "7".into())]);
    });
    ui.end_row();
    parity_field(ui, config);
    stop_bits_field(ui, config);
    ui.end_row();
    field(ui, "Flow control", |ui| {
        choice(ui, "flow", &mut config.flow_control, &serial::FLOW_CONTROLS.map(|(v, n)| (v, n.into())));
    });
    ui.end_row();
}

/// What is typed in the target list, and the row the arrow keys are on.
#[derive(Default)]
struct TargetSearch {
    text: String,
    row: usize,
}

pub fn target_list_id() -> egui::Id {
    egui::Id::unique("target-list")
}

/// A drop-down list of targets with a search field on top.
fn target_picker(ui: &mut egui::Ui, target: &mut String, targets: Option<&[String]>, search: &mut TargetSearch) {
    let label = match target.as_str() {
        "" => RichText::new("Choose...").color(theme::MUTED),
        name => RichText::new(name),
    };
    let button = egui::Button::new((label, egui::Atom::grow())).truncate().min_size(egui::vec2(WIDTH, 34.0));
    let button = ui.add(button);
    arrow(ui.painter(), button.rect.right_center() - egui::vec2(19.0, 0.0), true, theme::TEXT);
    if button.clicked() {
        *search = TargetSearch::default();
        if !targets.is_none_or(|targets| rtt::is_listed(targets, target)) {
            search.text = target.clone();
        }
    }
    let popup = egui::Popup::from_toggle_button_response(&button)
        .id(target_list_id())
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(300.0);
    popup.show(|ui| {
        // Taken before the text field sees them. Enter must not reach the dialog either.
        let pressed = |key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        let (up, down, enter) = (pressed(Key::ArrowUp), pressed(Key::ArrowDown), pressed(Key::Enter));
        let edit = text_edit(&mut search.text).hint_text("Search targets").desired_width(f32::INFINITY).show(ui);
        let edit = edit.response;
        if !edit.has_focus() {
            edit.request_focus();
        }
        if edit.changed() {
            search.row = 0;
        }
        let Some(targets) = targets else {
            ui.label(RichText::new("Loading...").color(theme::MUTED));
            return;
        };
        let found = rtt::matching(targets, &search.text);
        if found.is_empty() {
            ui.label(RichText::new("No matching targets").color(theme::MUTED));
            return;
        }
        let row = if down { search.row + 1 } else { search.row.saturating_sub(up as usize) };
        search.row = row.min(found.len() - 1);
        let mut chosen = enter.then(|| found[search.row]);
        // Only the rows in view are drawn, as there can be thousands.
        ui.spacing_mut().item_spacing.y = 0.0;
        let height = ui.spacing().interact_size.y;
        // Without a minimum, the list stays as low as it was with few rows.
        let list = egui::ScrollArea::vertical().max_height(260.0).min_scrolled_height(260.0).auto_shrink([false, true]);
        list.show_rows(ui, height, found.len(), |ui, rows| {
            let (area, first) = (ui.max_rect(), rows.start);
            let place = |row: usize| {
                let top = area.top() + (row as f32 - first as f32) * height;
                egui::Rect::from_min_size(egui::pos2(area.left(), top), egui::vec2(area.width(), height))
            };
            if up || down || edit.changed() {
                ui.scroll_to_rect(place(search.row), None);
            }
            ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                for i in rows {
                    let label = egui::Button::selectable(i == search.row, found[i]).min_size(egui::vec2(0.0, height));
                    if ui.add(label).clicked() {
                        chosen = Some(found[i]);
                    }
                }
            });
        });
        if let Some(name) = chosen {
            *target = name.to_owned();
            ui.close();
        }
    });
}

fn rtt_fields(ui: &mut egui::Ui, config: &mut RttConfig, probes: &mut Option<Probes>, search: &mut TargetSearch) {
    field(ui, "Connection", |ui| {
        let before = config.link;
        choice(ui, "link", &mut config.link, &rtt::LINKS.map(|(v, n)| (v, n.into())));
        if before != config.link {
            // Serial numbers differ between the two. Target names too, and the list helps to find the new one.
            config.probe.clear();
        }
    });
    if config.link == Link::Tcp {
        field(ui, "Server", |ui| {
            text_edit(&mut config.server).hint_text("localhost:19021").desired_width(WIDTH).show(ui);
        });
        ui.end_row();
        ui.label(RichText::new("The server chooses the target and where to search.").small().color(theme::MUTED));
        ui.end_row();
        return;
    }
    if probes.as_ref().is_none_or(|(link, ..)| *link != config.link) {
        *probes = Some((config.link, rtt::probes(config.link), rtt::missing(config.link)));
    }
    let missing = probes.as_ref().and_then(|(.., missing)| *missing);
    field(ui, "Probe serial number", |ui| {
        let opened = text_or_list(ui, &mut config.probe, "Any", "Connected probes", |ui, text| {
            let found = probes.as_ref().map_or(&[][..], |(_, p, _)| p);
            if ui.button("Any").clicked() {
                text.clear();
            }
            for probe in found {
                if ui.button(format!("{}  {}", probe.serial, probe.name)).clicked() {
                    *text = probe.serial.clone();
                }
            }
            if found.is_empty() {
                ui.label(RichText::new(missing.unwrap_or("No probes found")).color(theme::MUTED));
            }
        });
        if opened {
            *probes = None;
        }
    });
    ui.end_row();
    let ctx = ui.ctx().clone();
    let targets = rtt::targets(config.link, move || ctx.request_repaint());
    let listed = targets.is_none_or(|targets| rtt::is_listed(targets, &config.target));
    field(ui, if listed { "Target" } else { "Target (choose it again)" }, |ui| {
        target_picker(ui, &mut config.target, targets, search);
    });
    field(ui, "Channel", |ui| {
        number(ui, "channel", &mut config.channel, &std::array::from_fn::<_, 16, _>(|i| i as u32), "");
    });
    ui.end_row();
    field(ui, "RTT search", |ui| {
        choice(ui, "search", &mut config.search, &rtt::SEARCHES.map(|(v, n)| (v, n.into())));
    });
    match config.search {
        Search::Automatic => field(ui, "", |ui| {
            ui.label(RichText::new("Searches the RAM of the target").small().color(theme::MUTED));
        }),
        Search::Ranges => field(ui, "Ranges (start size, ...)", |ui| {
            ui.add(text_edit(&mut config.ranges).hint_text("0x20000000 0x10000").desired_width(WIDTH)).on_hover_text(
                "Start and size of each range, separated by commas:\n0x20000000 0x10000, 0x10000000 0x8000",
            );
        }),
        Search::Exact => field(ui, "Control block address", |ui| {
            ui.add(text_edit(&mut config.address).hint_text("0x20000000").desired_width(WIDTH))
                .on_hover_text("The address of _SEGGER_RTT in the map file");
        }),
    }
    ui.end_row();
    field(ui, "Interface", |ui| {
        choice(ui, "interface", &mut config.interface, &rtt::INTERFACES.map(|(v, n)| (v, n.into())));
    });
    field(ui, "Speed", |ui| {
        number(ui, "speed", &mut config.speed_khz, &rtt::SPEEDS, " kHz");
    });
    ui.end_row();
}
