//! Main window, and the collections behind it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use eframe::egui::gui_zoom::kb_shortcuts as zoom;
use eframe::egui::{
    self, Align, Button, Color32, CornerRadius, Frame, Key, KeyboardShortcut, Layout, Margin, Modifiers, Panel,
    RichText, Sense, vec2,
};

use crate::connection::{Ask, Connection, Status};
use crate::dialogs::{self, Answer, Dialog, Id, SessionForm};
use crate::layout::{Layout as Sections, Place};
use crate::log::{Log, Target};
use crate::modbus::{self, ModbusConfig};
use crate::platform::{self, SHORTCUT, SHORTCUT_NAME};
use crate::rtt::help;
use crate::session::{LINE_ENDINGS, LineEnding, SavedSession, SessionConfig};
use crate::ssh::{Local, config_file};
use crate::storage::{self, Settings};
use crate::terminal::{HISTORY, Terminal};
use crate::theme;
use crate::update::{self, State};
use crate::widgets::{arrow, choice, dot, help_link, logo, primary, quiet, switch, toggle};

const NEW_SESSION: KeyboardShortcut = KeyboardShortcut::new(SHORTCUT, Key::T);
const CLOSE_TAB: KeyboardShortcut = KeyboardShortcut::new(SHORTCUT, Key::W);
const FIND: KeyboardShortcut = KeyboardShortcut::new(SHORTCUT, Key::F);
/// Outside shells, where Ctrl+F belongs to the programs.
const FIND_SHORT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::F);
const NEXT_TAB: KeyboardShortcut = KeyboardShortcut::new(Modifiers::CTRL, Key::Tab);

struct Session {
    id: Id,
    saved: SavedSession,
    terminal: Arc<Mutex<Terminal>>,
    connection: Option<Connection>,
    input: Input,
    local: Arc<Local>,
    /// The password or passphrase typed for this session.
    secret: Option<String>,
    /// Whether to save what it receives to a file.
    log: bool,
    /// Whether to show when each line came. Not used by shells.
    times: bool,
    /// Whether to show the bytes received instead of the text.
    hex: bool,
    /// Whether the user has seen the question that stopped the connection.
    asked: bool,
    /// Used by Modbus sessions only.
    modbus: modbus::view::Panel,
}

/// The send field of a session.
#[derive(Default)]
struct Input {
    text: String,
    sent: Vec<String>,
    /// The sent line being shown, counted from the end. 0 is a new line.
    recalled: usize,
}

impl Session {
    fn connect(&mut self, ctx: &egui::Context) {
        let (config, ctx) = (self.saved.config.clone(), ctx.clone());
        let (local, secret, retry) = (self.local.clone(), self.secret.clone(), config.retry());
        self.asked = false;
        // Stops the old worker first, so that it releases the port.
        self.connection = None;
        let table = self.modbus.restart(&modbus_config(&config));
        let open = move || config.open(&local, secret.as_deref(), &table);
        self.connection = Some(Connection::start(self.terminal.clone(), open, retry, move || ctx.request_repaint()));
    }

    /// Whether it uses its hardware, or takes it as soon as it is there.
    fn is_live(&self) -> bool {
        matches!(self.status(), Status::Connected | Status::Waiting(_))
    }

    fn status(&self) -> Status {
        self.connection.as_ref().map_or(Status::Disconnected, Connection::status)
    }
}

/// A collection, or the drafts.
struct Group {
    id: Id,
    name: String,
    drafts: bool,
    /// `None` keeps the group in memory only.
    file: Option<PathBuf>,
    /// What the file contained when last read or written.
    on_disk: String,
    /// Why the file cannot be used. It is never overwritten in that state.
    error: Option<String>,
    sessions: Vec<Session>,
    active: bool,
    collapsed: bool,
}

pub struct App {
    ctx: egui::Context,
    logo: egui::TextureHandle,
    /// Folder of drafts and settings. `None` saves nothing.
    root: Option<PathBuf>,
    local: Arc<Local>,
    log_dir: PathBuf,
    settings: Settings,
    /// False when the settings file is unreadable, to leave it as it is.
    settings_writable: bool,
    /// The collections, followed by the drafts.
    groups: Vec<Group>,
    /// The open tabs.
    layout: Sections,
    updates: update::Updates,
    next_id: Id,
    dialog: Option<Dialog>,
    notice: Option<String>,
    /// Gives the keyboard to the terminal as soon as possible.
    focus_terminal: bool,
    had_focus: bool,
}

/// The settings of a Modbus session, or the usual ones for sessions that do not use them.
fn modbus_config(config: &SessionConfig) -> ModbusConfig {
    if let SessionConfig::Modbus(config) = config { config.clone() } else { ModbusConfig::default() }
}

fn send_field_id(session: Id) -> egui::Id {
    egui::Id::unique(("send-field", session))
}

/// A tab being dragged. Sessions of the sidebar are dragged as their `Id`.
struct DraggedTab(Id);

/// Starts, moves or stops the log of a session, as needed.
fn set_log(session: &Session, dir: &std::path::Path, group: &str) {
    let target = session.log.then(|| Target::new(dir, group, &session.saved.name));
    let mut terminal = session.terminal.lock().unwrap();
    if terminal.log.as_ref().map(Log::target) != target.as_ref() {
        terminal.log = target.map(Log::new);
    }
}

/// What the target of `--demo send` says, also shown in the README.
const DEMO_BOOT: &str = "*** Booting firmware 1.4.2 ***\n\
    \x1b[32m[I]\x1b[0m clock: 64 MHz, reset by pin\n\
    \x1b[32m[I]\x1b[0m flash: 412 KB free\n\
    \x1b[32m[I]\x1b[0m radio: registered, -71 dBm\n\
    \x1b[33m[W] battery: 3.41 V, below 3.50 V\x1b[0m\n\
    \x1b[31m[E] sensor 2: no answer, code -5\x1b[0m\n\
    ┌────────┬─────────┬────────┐\n\
    │ sensor │ value   │ status │\n\
    ├────────┼─────────┼────────┤\n\
    │ 1      │ 23.4 °C │ \x1b[32mok\x1b[0m     │\n\
    │ 2      │ -       │ \x1b[31mfailed\x1b[0m │\n\
    └────────┴─────────┴────────┘\n\
    \x1b[35mshell>\x1b[0m ";

/// What the user asked for in the sidebar, applied after drawing it.
enum Action {
    /// In a tab that the next one replaces.
    Peek(Id),
    /// In a tab that stays.
    Keep(Id),
    Split(Id, Place),
    Duplicate(Id),
    Edit(Id),
    Delete(Id),
    Move {
        session: Id,
        to: Id,
    },
    Collapse(Id),
    SetActive(Id, bool),
    Rename(Id),
    NewSession(Id),
    NewCollection,
    OpenFolder,
    ChangeFolder,
}

impl App {
    /// Handles `--demo`, optionally followed by `dialog`, `rtt`, `target`, `collection`, `send`, `modbus`, `sections`, `shell`, `updating`, `updated` or `waiting`, in debug builds.
    pub fn from_args(ctx: &egui::Context) -> Self {
        if cfg!(debug_assertions) {
            let mut args = std::env::args().skip_while(|a| a != "--demo");
            if args.next().is_some() {
                let dir = std::env::temp_dir().join("piggyterm-demo");
                let mut app = Self::new(ctx, None, Local::isolated(&dir));
                app.add_demo(args.next().as_deref());
                return app;
            }
        }
        let root = platform::data_dir();
        let missing = root.is_none();
        let local = Local::new(root.as_deref().unwrap_or(&std::env::temp_dir()));
        let mut app = Self::new(ctx, root, local);
        app.look_for_updates();
        if missing {
            app.notice = Some("The folder for the data is not available, so nothing will be saved".into());
        }
        app
    }

    fn look_for_updates(&mut self) {
        if self.updates.started() {
            return;
        }
        let ctx = self.ctx.clone();
        self.updates = if self.settings.skip_update_check {
            update::Updates::default()
        } else {
            update::Updates::check(move || ctx.request_repaint())
        };
    }

    pub fn new(ctx: &egui::Context, root: Option<PathBuf>, local: Local) -> Self {
        theme::install(ctx);
        // The same keys change only the text of the terminals.
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let mut app = Self {
            ctx: ctx.clone(),
            logo: logo(ctx),
            log_dir: root.clone().unwrap_or_else(|| std::env::temp_dir().join("piggyterm-demo")).join("logs"),
            root,
            local: Arc::new(local),
            settings: Settings::default(),
            settings_writable: true,
            groups: Vec::new(),
            layout: Sections::default(),
            updates: update::Updates::default(),
            next_id: 0,
            dialog: None,
            notice: None,
            focus_terminal: false,
            had_focus: true,
        };
        if let Some(root) = &app.root {
            let loaded = storage::read(&root.join("settings.toml"))
                .map_err(|e| e.to_string())
                .and_then(|text| toml::from_str(&text).map_err(|e| e.to_string()));
            match loaded {
                Ok(settings) => app.settings = settings,
                Err(e) => {
                    app.settings_writable = false;
                    app.notice = Some(format!("Cannot read settings.toml, so settings will not be saved: {e}"));
                }
            }
        }
        app.set_text_size(app.settings.text_size.unwrap_or(theme::TEXT_SIZE));
        let drafts = app.root.as_ref().map(|r| r.join("drafts.toml"));
        app.add_group("Drafts".into(), drafts, true);
        app.sync_from_disk();
        app
    }

    fn add_demo(&mut self, mode: Option<&str>) {
        let session = |name: &str, port: &str| SavedSession {
            name: name.into(),
            config: SessionConfig::Serial(crate::serial::SerialConfig { port: port.into(), ..Default::default() }),
        };
        let rtt = crate::rtt::RttConfig {
            target: "nRF52840_xxAA".into(),
            search: crate::rtt::Search::Ranges,
            ranges: "0x20000000 0x40000".into(),
            ..Default::default()
        };
        let rtt = SavedSession { name: "nrf52-dk".into(), config: SessionConfig::Rtt(rtt) };
        let bench = self.add_group("Test bench".into(), None, false);
        let server = self.add_group("Field units".into(), None, false);
        let id = self.add_session(bench, session("sensor-uart", "COM7"));
        self.add_session(bench, session("modem-uart", "COM12"));
        self.add_session(server, session("gateway", "COM5"));
        self.add_session(bench, rtt.clone());
        let drafts = self.drafts();
        self.add_session(drafts, session("COM3", "COM3"));
        self.session(id).unwrap().terminal.lock().unwrap().feed(
            "boot: firmware 1.4.2\n\x1b[32m[I]\x1b[0m radio: registered\n\x1b[33m[W] radio: weak signal\x1b[0m\n\
             \x1b[31m[E] flash: write failed, code -5\x1b[0m\n┌──────────┬───────┐\n│ sensor   │ 23.4° │\n\
             └──────────┴───────┘\n\x1b[7m inverse \x1b[0m \x1b[4munderline\x1b[0m \x1b[48;5;24m 256 colors \x1b[0m \
             perché così ok\n> "
                .as_bytes(),
        );
        self.open(id);
        match mode {
            Some("dialog") => self.new_session_form(bench),
            Some("no-jlink") => {
                crate::rtt::hide_jlink_software();
                let mut form = SessionForm::new(bench);
                form.fill(rtt);
                self.dialog = Some(Dialog::Session(form));
            }
            Some(missing @ ("no-jlink-connected" | "no-st-driver")) => {
                let session = self.groups.iter().flat_map(|g| &g.sessions).find(|s| s.saved == rtt).unwrap().id;
                if missing == "no-jlink-connected" {
                    crate::rtt::hide_jlink_software();
                    self.connect(session);
                } else {
                    let open = || Err(std::io::Error::other(help::NO_ST_DRIVER));
                    let (terminal, retry) = (self.session(session).unwrap().terminal.clone(), rtt.config.retry());
                    self.session(session).unwrap().connection = Some(Connection::start(terminal, open, retry, || {}));
                }
                self.open(session);
            }
            Some("rtt" | "target" | "other-target") => {
                let mut form = SessionForm::new(bench);
                let mut rtt = rtt;
                if let (Some("other-target"), SessionConfig::Rtt(config)) = (mode, &mut rtt.config) {
                    config.target = "nRF54L15".into();
                }
                form.fill(rtt);
                self.dialog = Some(Dialog::Session(form));
                if mode == Some("target") {
                    egui::Popup::open_id(&self.ctx, crate::dialogs::target_list_id());
                }
            }
            Some("updating") => self.updates.set(State::Downloading(42)),
            Some("updated") => self.updates.set(State::Ready),
            Some("collection") => self.dialog = Some(Dialog::Collection { rename: None, name: String::new() }),
            Some("shell" | "shell-form") => {
                let saved = SavedSession { name: "local".into(), config: SessionConfig::Shell(Default::default()) };
                if mode == Some("shell-form") {
                    let mut form = SessionForm::new(bench);
                    form.fill(saved);
                    self.dialog = Some(Dialog::Session(form));
                } else {
                    let id = self.add_session(bench, saved);
                    self.connect(id);
                    self.open(id);
                }
            }
            Some("ssh" | "password" | "trust") => {
                let config = crate::ssh::SshConfig {
                    host: "gateway.example.com".into(),
                    user: "root".into(),
                    auth: crate::ssh::Auth::Key,
                    ..Default::default()
                };
                let (host, port, summary) = (config.host.clone(), config.port, config.summary());
                let saved = SavedSession { name: "gateway".into(), config: SessionConfig::Ssh(config) };
                let session = self.add_session(server, saved.clone());
                self.open(session);
                self.dialog = Some(match mode {
                    Some("password") => Dialog::Secret {
                        session,
                        name: String::new(),
                        label: format!("Password of {summary}"),
                        message: "Password needed".into(),
                        text: String::new(),
                        remember: true,
                    },
                    Some("trust") => Dialog::Trust {
                        session,
                        host,
                        port,
                        fingerprint: "SHA256:3kZ0p1mV5n2S8xQeT7rB4uYcW9dHfJgLaKoNiMvXs6E".into(),
                        key: String::new(),
                    },
                    _ => {
                        let mut form = SessionForm::new(server);
                        form.fill(saved);
                        Dialog::Session(form)
                    }
                });
            }
            Some("send" | "lines" | "log" | "modbus" | "find" | "history" | "times" | "hex" | "split" | "sections") => {
                // A target that answers with what it receives.
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                let server = listener.local_addr().unwrap().to_string();
                std::thread::spawn(move || {
                    for mut stream in listener.incoming().flatten() {
                        let _ = std::io::Write::write_all(&mut stream, DEMO_BOOT.as_bytes());
                        let _ = std::io::copy(&mut stream.try_clone().unwrap(), &mut stream);
                    }
                });
                let config = crate::rtt::RttConfig { link: crate::rtt::Link::Tcp, server, ..Default::default() };
                let id = self.add_session(
                    bench,
                    SavedSession { name: "sensor-node".into(), config: SessionConfig::Rtt(config) },
                );
                let ctx = self.ctx.clone();
                self.session(id).unwrap().log = mode == Some("log");
                self.session(id).unwrap().times = mode == Some("times");
                self.update_logs();
                self.session(id).unwrap().connect(&ctx);
                self.open(id);

                let config = ModbusConfig { server: modbus::demo::serve(), ..Default::default() };
                let saved = SavedSession { name: "press-plc".into(), config: SessionConfig::Modbus(config) };
                let plc = self.add_session(bench, saved);
                let session = self.session(plc).unwrap();
                session.modbus.open_traffic();
                session.connect(&ctx);
                self.open(plc);
                if mode != Some("modbus") {
                    self.open(id);
                }
                if mode == Some("hex") {
                    self.session(id).unwrap().hex = true;
                }
                if mode == Some("lines") {
                    self.put(self.groups[0].sessions[0].id, self.layout.front(), Place::Left);
                }
                if mode == Some("sections") {
                    // The first picture of the README.
                    self.put(plc, self.layout.front(), Place::Right);
                    self.open(id);
                }
                if mode == Some("split") {
                    self.put(plc, self.layout.front(), Place::Right);
                    let serial = self.groups[0].sessions[0].id;
                    self.put(serial, self.layout.front(), Place::Below);
                    self.peek(self.groups.last().unwrap().sessions[0].id);
                    self.open(id);
                    self.updates.set(State::Available("9.9.9".into()));
                }
                if mode == Some("history") {
                    let mut terminal = self.session(id).unwrap().terminal.lock().unwrap();
                    terminal.feed(DEMO_BOOT.repeat(13_000 / DEMO_BOOT.lines().count()).as_bytes());
                }
                if mode == Some("find") {
                    self.find();
                    let mut terminal = self.session(id).unwrap().terminal.lock().unwrap();
                    terminal.feed(DEMO_BOOT.as_bytes());
                    terminal.find(r"sensor( \d)?", true);
                }
            }
            Some("modbus-dialog") => {
                let config = ModbusConfig { link: modbus::Link::Rtu, ..Default::default() };
                let mut form = SessionForm::new(bench);
                form.fill(SavedSession { name: "press-plc".into(), config: SessionConfig::Modbus(config) });
                self.dialog = Some(Dialog::Session(form));
            }
            Some("waiting") => self.set_active(bench, true),
            _ => {}
        }
    }

    // Lookup

    fn id(&mut self) -> Id {
        self.next_id += 1;
        self.next_id
    }

    fn drafts(&self) -> Id {
        self.groups.iter().find(|g| g.drafts).unwrap().id
    }

    fn group(&mut self, id: Id) -> Option<&mut Group> {
        self.groups.iter_mut().find(|g| g.id == id)
    }

    fn group_of(&mut self, session: Id) -> Option<&mut Group> {
        self.groups.iter_mut().find(|g| g.sessions.iter().any(|s| s.id == session))
    }

    fn session(&mut self, id: Id) -> Option<&mut Session> {
        self.groups.iter_mut().flat_map(|g| &mut g.sessions).find(|s| s.id == id)
    }

    // Files

    fn collections_dir(&self) -> Option<PathBuf> {
        self.settings.collections_dir.clone().or_else(|| Some(self.root.as_ref()?.join("collections")))
    }

    fn save_settings(&mut self) {
        let Some(root) = self.root.as_ref().filter(|_| self.settings_writable) else {
            return;
        };
        let text = toml::to_string(&self.settings).expect("settings are always valid TOML");
        if let Err(e) = storage::write(&root.join("settings.toml"), &text) {
            self.notice = Some(format!("Cannot save the settings: {e}"));
        }
    }

    fn add_group(&mut self, name: String, file: Option<PathBuf>, drafts: bool) -> Id {
        let id = self.id();
        let active = !drafts && self.settings.active.contains(&name);
        let group = Group {
            id,
            name,
            drafts,
            file,
            on_disk: String::new(),
            error: None,
            sessions: Vec::new(),
            active,
            collapsed: false,
        };
        self.groups.push(group);
        // By name, with the drafts last.
        self.groups.sort_by_key(|g| (g.drafts, g.name.to_lowercase()));
        id
    }

    /// Picks up files that were added, changed or removed outside the app, for example by Git.
    fn sync_from_disk(&mut self) {
        if self.root.is_none() {
            return;
        }
        let files = match self.collections_dir().map(|dir| storage::collection_files(&dir)) {
            Some(Ok(files)) => files,
            Some(Err(e)) => {
                self.notice = Some(format!("Cannot read the collections folder: {e}"));
                return;
            }
            None => return,
        };
        self.groups.retain(|g| g.drafts || g.file.as_ref().is_some_and(|f| files.contains(f)));
        for file in files {
            if !self.groups.iter().any(|g| g.file.as_ref() == Some(&file)) {
                self.add_group(storage::collection_name(&file), Some(file), false);
            }
        }
        for id in self.groups.iter().map(|g| g.id).collect::<Vec<_>>() {
            self.reload(id);
        }
        self.drop_lost_tabs();
    }

    /// Reads a group again if its file changed. Returns whether it had changed.
    fn reload(&mut self, id: Id) -> bool {
        let Some(group) = self.group(id) else {
            return false;
        };
        let Some(file) = &group.file else {
            return false;
        };
        let result = storage::read(file).map_err(|e| e.to_string());
        if result.as_ref().is_ok_and(|text| *text == group.on_disk && group.error.is_none()) {
            return false;
        }
        let parsed = result.and_then(|text| Ok((storage::parse(&text)?, text)));
        let (saved, text) = match parsed {
            Ok(parsed) => parsed,
            Err(e) => {
                let changed = group.error.as_ref() != Some(&e);
                group.error = Some(e);
                return changed;
            }
        };
        group.error = None;
        group.on_disk = text;
        // Unchanged sessions keep their connection and their output.
        let mut added = Vec::new();
        let mut old = std::mem::take(&mut group.sessions);
        let active = group.active;
        let name = group.name.clone();
        let mut sessions = Vec::new();
        for saved in saved {
            sessions.push(match old.iter().position(|s| s.saved == saved) {
                Some(i) => old.remove(i),
                None => {
                    let mut session = self.build_session(saved);
                    let path = format!("{name}/{}", session.saved.name);
                    session.log = self.settings.log.contains(&path);
                    session.times = self.settings.times.contains(&path);
                    set_log(&session, &self.log_dir, &name);
                    added.push(session.id);
                    session
                }
            });
        }
        self.group(id).unwrap().sessions = sessions;
        if active {
            added.into_iter().for_each(|id| self.connect_if_free(id));
        }
        true
    }

    /// Checks that a group can be changed without losing what is on disk.
    fn can_edit(&mut self, id: Id) -> bool {
        if self.reload(id) {
            self.drop_lost_tabs();
            let name = self.group(id).map(|g| g.name.clone()).unwrap_or_default();
            self.notice = Some(format!("{name} was changed by another program and has been reloaded. Try again"));
            return false;
        }
        match self.group(id) {
            Some(Group { error: Some(e), name, .. }) => {
                self.notice = Some(format!("Fix the file of {name} first: {e}"));
                false
            }
            Some(_) => true,
            None => false,
        }
    }

    fn save(&mut self, id: Id) -> bool {
        let Some(group) = self.group(id) else {
            return false;
        };
        let Some(file) = &group.file else { return true };
        let text = storage::serialize(group.sessions.iter().map(|s| &s.saved));
        match storage::write(file, &text) {
            Ok(()) => {
                group.on_disk = text;
                true
            }
            Err(e) => {
                self.notice = Some(format!("Cannot save {}: {e}", group.name));
                false
            }
        }
    }

    // Changes

    fn build_session(&mut self, saved: SavedSession) -> Session {
        let terminal = Arc::new(Mutex::new(Terminal::new(saved.config.lf_is_newline())));
        Session {
            id: self.id(),
            modbus: modbus::view::Panel::new(&modbus_config(&saved.config)),
            saved,
            terminal,
            connection: None,
            input: Input::default(),
            local: self.local.clone(),
            secret: None,
            log: false,
            times: false,
            hex: false,
            asked: false,
        }
    }

    /// Adds a session without saving it.
    fn add_session(&mut self, group: Id, saved: SavedSession) -> Id {
        let session = self.build_session(saved);
        let id = session.id;
        self.group(group).unwrap().sessions.push(session);
        id
    }

    fn submit_session(&mut self, form: SessionForm) {
        let saved = form.session();
        match form.edit {
            None => {
                if !self.can_edit(form.group) {
                    return self.dialog = Some(Dialog::Session(form));
                }
                let id = self.add_session(form.group, saved);
                self.save(form.group);
                self.connect(id);
                self.open(id);
            }
            Some(id) => {
                let Some(group) = self.group_of(id).map(|g| g.id) else {
                    return;
                };
                if !self.can_edit(group) {
                    return;
                }
                let session = self.session(id).unwrap();
                let reconnect = session.saved.config != saved.config && session.connection.is_some();
                if session.saved.config != saved.config {
                    session.secret = None;
                }
                session.terminal.lock().unwrap().set_lf_is_newline(saved.config.lf_is_newline());
                session.saved = saved;
                if reconnect {
                    self.connect(id);
                }
                self.save(group);
                self.move_session(id, form.group);
                self.focus_terminal = true;
            }
        }
    }

    fn move_session(&mut self, id: Id, to: Id) {
        let Some(from) = self.group_of(id).map(|g| g.id) else {
            return;
        };
        if from == to || !self.can_edit(from) || !self.can_edit(to) {
            return;
        }
        let source = self.group(from).unwrap();
        let index = source.sessions.iter().position(|s| s.id == id).unwrap();
        let session = source.sessions.remove(index);
        let target = self.group(to).unwrap();
        target.sessions.push(session);
        // The destination first: if that fails, the session is still in its old file.
        if !self.save(to) {
            let session = self.group(to).unwrap().sessions.pop().unwrap();
            self.group(from).unwrap().sessions.insert(index, session);
            return;
        }
        self.save(from);
        let active = self.group(to).unwrap().active;
        if active && self.session(id).unwrap().connection.is_none() {
            self.connect_if_free(id);
        }
    }

    /// Connects every session, or disconnects them all. The workers then retry on their own, and a
    /// session disconnected by hand stays so until it is connected again.
    fn set_active(&mut self, id: Id, active: bool) {
        let Some(group) = self.group(id) else { return };
        group.active = active;
        if active {
            let idle = group.sessions.iter().filter(|s| !s.is_live()).map(|s| s.id).collect::<Vec<_>>();
            idle.into_iter().for_each(|id| self.connect_if_free(id));
        } else {
            group.sessions.iter_mut().for_each(|s| s.connection = None);
        }
        self.save_active();
    }

    /// The sessions that have the hardware another one needs.
    fn rivals(&self, id: Id) -> Vec<&Session> {
        let sessions = || self.groups.iter().flat_map(|g| &g.sessions);
        let Some(session) = sessions().find(|s| s.id == id) else { return Vec::new() };
        sessions().filter(|s| s.id != id && s.is_live() && s.saved.config.conflicts(&session.saved.config)).collect()
    }

    /// Connects what the user asked for, in place of the sessions that have its hardware.
    fn connect(&mut self, id: Id) {
        for rival in self.rivals(id).iter().map(|s| s.id).collect::<Vec<_>>() {
            self.session(rival).unwrap().connection = None;
        }
        self.layout.keep(id);
        let ctx = self.ctx.clone();
        if let Some(session) = self.session(id) {
            session.connect(&ctx);
        }
    }

    /// Connects on behalf of Auto, which never takes the hardware from another session.
    fn connect_if_free(&mut self, id: Id) {
        if self.rivals(id).is_empty() {
            self.connect(id);
        }
    }

    fn save_active(&mut self) {
        let names: Vec<_> = self.groups.iter().filter(|g| g.active).map(|g| g.name.clone()).collect();
        if names != self.settings.active {
            self.settings.active = names;
            self.save_settings();
        }
    }

    /// Follows the names of sessions and collections in the settings, and reports logs that cannot be written.
    fn update_logs(&mut self) {
        let (mut names, mut times) = (Vec::new(), Vec::new());
        for group in &self.groups {
            // The sessions of an unreadable file are not known now.
            let unknown = |name: &&String| name.split_once('/').is_some_and(|(g, _)| g == group.name);
            if group.error.is_some() && group.sessions.is_empty() {
                names.extend(self.settings.log.iter().filter(unknown).cloned());
                times.extend(self.settings.times.iter().filter(unknown).cloned());
            }
            for session in &group.sessions {
                set_log(session, &self.log_dir, &group.name);
                let shows_times = session.times && !session.saved.config.is_shell();
                session.terminal.lock().unwrap().show_times = shows_times;
                if shows_times {
                    times.push(format!("{}/{}", group.name, session.saved.name));
                }
                if session.log {
                    names.push(format!("{}/{}", group.name, session.saved.name));
                    let error = session.terminal.lock().unwrap().log.as_mut().and_then(Log::take_error);
                    self.notice = error.or(self.notice.take());
                }
            }
        }
        if names != self.settings.log || times != self.settings.times {
            (self.settings.log, self.settings.times) = (names, times);
            self.save_settings();
        }
    }

    fn show_log(&mut self, id: Id) {
        let Some(group) = self.group_of(id).map(|g| g.name.clone()) else { return };
        let name = self.session(id).unwrap().saved.name.clone();
        let target = Target::new(&self.log_dir, &group, &name);
        let file = target.file();
        let shown = if file.is_file() {
            platform::show_file(&file)
        } else {
            let dir = if target.dir.is_dir() { target.dir } else { self.log_dir.clone() };
            let _ = std::fs::create_dir_all(&dir);
            platform::show_folder(&dir)
        };
        if let Err(e) = shown {
            self.notice = Some(format!("Cannot open the folder: {e}"));
        }
    }

    fn submit_collection(&mut self, rename: Option<Id>, name: String) {
        let file = self.collections_dir().filter(|_| self.root.is_some()).map(|d| d.join(format!("{name}.toml")));
        let Some(id) = rename else {
            if file.as_ref().is_some_and(|f| f.exists()) {
                self.notice = Some(format!("A file for {name} already exists"));
                return self.sync_from_disk();
            }
            let id = self.add_group(name, file, false);
            self.save(id);
            return;
        };
        if !self.can_edit(id) {
            return;
        }
        let group = self.group(id).unwrap();
        if let (Some(from), Some(to)) = (&group.file, &file) {
            let same = from.to_string_lossy().to_lowercase() == to.to_string_lossy().to_lowercase();
            let result = if !same && to.exists() {
                Err("a file with that name already exists".to_owned())
            } else {
                std::fs::rename(from, to).map_err(|e| e.to_string())
            };
            if let Err(e) = result {
                self.notice = Some(format!("Cannot rename the collection: {e}"));
                return;
            }
        }
        group.name = name;
        group.file = file;
        self.groups.sort_by_key(|g| (g.drafts, g.name.to_lowercase()));
        self.save_active();
    }

    /// Deletes a session or a collection.
    fn delete(&mut self, id: Id) {
        if let Some(group) = self.group_of(id).map(|g| g.id) {
            if self.can_edit(group) {
                self.group(group).unwrap().sessions.retain(|s| s.id != id);
                self.save(group);
            }
        } else if self.can_edit(id) {
            let file = self.group(id).unwrap().file.clone();
            if let Some(Err(e)) = file.map(std::fs::remove_file) {
                self.notice = Some(format!("Cannot delete the collection: {e}"));
                return;
            }
            self.groups.retain(|g| g.id != id);
            self.save_active();
        }
        self.drop_lost_tabs();
    }

    fn change_folder(&mut self, dir: PathBuf) {
        self.settings.collections_dir = Some(dir);
        self.save_settings();
        self.sync_from_disk();
    }

    // Tabs

    fn open(&mut self, id: Id) {
        self.layout.open(id);
        self.opened(id);
    }

    fn peek(&mut self, id: Id) {
        self.layout.peek(id);
        self.opened(id);
    }

    /// Puts a session in a section, or in a new one beside it.
    fn put(&mut self, id: Id, section: u64, place: Place) {
        self.layout.put(id, section, place);
        self.layout.keep(id);
        self.opened(id);
    }

    fn opened(&mut self, id: Id) {
        self.focus_terminal = true;
        // Questions wait for the session to be in front.
        if let Some(session) = self.session(id) {
            session.asked = false;
        }
    }

    /// Closes a tab. Sessions of an active collection stay connected in the background.
    fn close(&mut self, id: Id) {
        if !self.group_of(id).is_some_and(|g| g.active) {
            if let Some(session) = self.session(id) {
                session.connection = None;
            }
        }
        self.focus_terminal |= self.current() == Some(id);
        self.layout.close(id);
    }

    fn drop_lost_tabs(&mut self) {
        let before = self.current();
        let sessions: Vec<_> = self.groups.iter().flat_map(|g| &g.sessions).map(|s| s.id).collect();
        self.layout.retain(|id| sessions.contains(&id));
        self.focus_terminal |= self.current() != before;
    }

    fn current(&self) -> Option<Id> {
        self.layout.current()
    }

    fn new_session_form(&mut self, group: Id) {
        let mut form = SessionForm::new(group);
        form.hosts = config_file::hosts(&self.local.dir);
        self.dialog = Some(Dialog::Session(form));
    }

    fn shortcuts(&mut self) {
        if self.dialog.is_some() {
            return;
        }
        let ctx = self.ctx.clone();
        let pressed = |s| ctx.input_mut(|i| i.consume_shortcut(&s));
        if pressed(NEW_SESSION) {
            self.new_session_form(self.drafts());
        }
        if pressed(CLOSE_TAB) {
            if let Some(id) = self.current() {
                self.close(id);
            }
        }
        let session = self.current().and_then(|id| self.session(id));
        let shell = session.is_none_or(|s| s.saved.config.is_shell());
        if pressed(FIND) || (!shell && pressed(FIND_SHORT)) {
            self.find();
        }
        let size = self.settings.text_size.unwrap_or(theme::TEXT_SIZE);
        if pressed(zoom::ZOOM_IN) || pressed(zoom::ZOOM_IN_SECONDARY) {
            self.set_text_size(size + 1.0);
        }
        if pressed(zoom::ZOOM_OUT) {
            self.set_text_size(size - 1.0);
        }
        if pressed(zoom::ZOOM_RESET) {
            self.set_text_size(theme::TEXT_SIZE);
        }
        if pressed(NEXT_TAB) {
            if let Some(id) = self.layout.next() {
                self.open(id);
            }
        }
    }

    fn set_text_size(&mut self, size: f32) {
        let size = size.clamp(8.0, 32.0);
        theme::set_text_size(&self.ctx, size);
        let changed = Some(size).filter(|s| *s != theme::TEXT_SIZE);
        if changed != self.settings.text_size {
            self.settings.text_size = changed;
            self.save_settings();
        }
    }

    /// Opens the search in the terminal, which for Modbus is the traffic.
    fn find(&mut self) {
        let Some(session) = self.current().and_then(|id| self.session(id)) else { return };
        session.hex = false;
        session.terminal.lock().unwrap().search.open();
        session.modbus.open_traffic();
        self.focus_terminal = false;
    }

    fn apply(&mut self, action: Action) {
        match action {
            Action::Peek(id) => self.peek(id),
            Action::Keep(id) => {
                self.open(id);
                self.layout.keep(id);
            }
            Action::Split(id, place) => self.put(id, self.layout.front(), place),
            Action::Duplicate(id) => {
                let Some(group) = self.group_of(id).map(|g| g.id) else { return };
                let mut saved = self.session(id).unwrap().saved.clone();
                saved.name.push_str(" copy");
                self.new_session_form(group);
                if let Some(Dialog::Session(form)) = &mut self.dialog {
                    form.fill(saved);
                }
            }
            Action::Edit(id) => {
                let Some(group) = self.group_of(id).map(|g| g.id) else {
                    return;
                };
                let saved = self.session(id).unwrap().saved.clone();
                let mut form = SessionForm::edit(id, group, saved);
                form.hosts = config_file::hosts(&self.local.dir);
                self.dialog = Some(Dialog::Session(form));
            }
            Action::Delete(id) => {
                let question = if let Some(session) = self.session(id) {
                    format!("Delete the session {}?", session.saved.name)
                } else if let Some(group) = self.group(id) {
                    match group.sessions.len() {
                        0 => format!("Delete the collection {}?", group.name),
                        1 => format!("Delete the collection {} and its session?", group.name),
                        n => format!("Delete the collection {} and its {n} sessions?", group.name),
                    }
                } else {
                    return;
                };
                self.dialog = Some(Dialog::Delete { target: id, question });
            }
            Action::Move { session, to } => self.move_session(session, to),
            Action::Collapse(id) => {
                if let Some(group) = self.group(id) {
                    group.collapsed = !group.collapsed;
                }
            }
            Action::SetActive(id, active) => self.set_active(id, active),
            Action::Rename(id) => {
                let Some(name) = self.group(id).map(|g| g.name.clone()) else {
                    return;
                };
                self.dialog = Some(Dialog::Collection { rename: Some(id), name });
            }
            Action::NewSession(group) => self.new_session_form(group),
            Action::NewCollection => self.dialog = Some(Dialog::Collection { rename: None, name: String::new() }),
            Action::OpenFolder => {
                let Some(dir) = self.collections_dir() else {
                    return;
                };
                let opened = std::fs::create_dir_all(&dir).and_then(|()| platform::show_folder(&dir));
                if let Err(e) = opened {
                    self.notice = Some(format!("Cannot open the folder: {e}"));
                }
            }
            Action::ChangeFolder => {
                let start = self.collections_dir().unwrap_or_default();
                if let Some(dir) = rfd::FileDialog::new().set_directory(start).pick_folder() {
                    self.change_folder(dir);
                }
            }
        }
    }

    // Drawing

    /// Offers the new version, when there is one.
    fn update_line(&mut self, ui: &mut egui::Ui) {
        let line = |ui: &mut egui::Ui, text: String, hint: &str| {
            let text = RichText::new(text).color(theme::PINK);
            ui.add(Button::new(text).fill(Color32::TRANSPARENT)).on_hover_text(hint)
        };
        match self.updates.state() {
            State::Latest => {}
            State::Available(version) => {
                let button = line(ui, format!("Update to {version}"), "Your sessions stay open. Right click for more");
                button.context_menu(|ui| {
                    if ui.button("What is new").clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(update::PAGE));
                    }
                });
                if button.clicked() {
                    let ctx = self.ctx.clone();
                    self.updates.install(version, move || ctx.request_repaint());
                }
            }
            State::Downloading(percent) => {
                ui.horizontal(|ui| {
                    ui.add_space(ui.spacing().button_padding.x);
                    ui.label(RichText::new(format!("Downloading the update: {percent}%")).color(theme::MUTED));
                });
            }
            State::Ready => {
                let hint = "Closes the open sessions. Otherwise the new version starts the next time";
                if line(ui, "Restart to update".into(), hint).clicked() {
                    update::restart_at_end();
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            State::Failed(version, error) => {
                self.notice = Some(format!("Cannot update from here, so the page to download it was opened: {error}"));
                self.updates.set(State::Available(version));
                ui.ctx().open_url(egui::OpenUrl::new_tab(update::PAGE));
            }
        }
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let mut action = None;
        let mut look = !self.settings.skip_update_check;
        ui.horizontal(|ui| {
            let logo = egui::Image::new(&self.logo).fit_to_exact_size(vec2(28.0, 28.0));
            ui.add(logo.sense(Sense::click())).on_hover_text("Right click for the version").context_menu(|ui| {
                ui.label(RichText::new(concat!("piggyterm ", env!("CARGO_PKG_VERSION"))).color(theme::MUTED));
                ui.checkbox(&mut look, "Look for new versions").on_hover_text("On GitHub, when piggyterm starts");
            });
            ui.label(RichText::new("piggyterm").size(16.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let add = Button::new(RichText::new("+").size(18.0).color(theme::PINK));
                if ui.add_sized([34.0, 34.0], add).on_hover_text(format!("New session ({SHORTCUT_NAME}T)")).clicked() {
                    action = Some(Action::NewSession(self.drafts()));
                }
            });
        });
        ui.add_space(8.0);
        if look == self.settings.skip_update_check {
            self.settings.skip_update_check = !look;
            self.save_settings();
            self.look_for_updates();
        }

        Panel::bottom("sidebar-footer").show_separator_line(false).frame(Frame::new()).show(ui, |ui| {
            self.update_line(ui);
            ui.horizontal(|ui| {
                if ui.add(quiet("+ New collection")).clicked() {
                    action = Some(Action::NewCollection);
                }
                if self.root.is_some() {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let show = ui.add(quiet("Show folder")).on_hover_text("Right click to use another folder");
                        if show.clicked() {
                            action = Some(Action::OpenFolder);
                        }
                        show.context_menu(|ui| {
                            if ui.button("Change folder...").clicked() {
                                action = Some(Action::ChangeFolder);
                            }
                        });
                    });
                }
            });
        });
        let names: Vec<_> = self.groups.iter().map(|g| (g.id, g.name.clone())).collect();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for group in &self.groups {
                self.group_section(ui, group, &names, &mut action);
                ui.add_space(10.0);
            }
        });
        if let Some(action) = action {
            self.apply(action);
        }
    }

    fn group_section(&self, ui: &mut egui::Ui, group: &Group, names: &[(Id, String)], action: &mut Option<Action>) {
        let background = ui.painter().add(egui::Shape::Noop);
        let section = ui.vertical(|ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let switch_width = if group.drafts { 0.0 } else { 78.0 + ui.spacing().item_spacing.x };
                let size = vec2(ui.available_width() - switch_width, 32.0);
                let (rect, header) = ui.allocate_exact_size(size, Sense::click());
                header.widget_info(|| {
                    egui::WidgetInfo::selected(egui::Role::Button, true, !group.collapsed, &group.name)
                });
                let color = if header.hovered() || header.has_focus() { theme::TEXT } else { theme::MUTED };
                arrow(ui.painter(), rect.left_center() + vec2(12.0, 0.0), !group.collapsed, color);
                let font = egui::TextStyle::Body.resolve(ui.style());
                let clip = ui.painter().with_clip_rect(rect);
                clip.text(rect.left_center() + vec2(26.0, 0.0), egui::Align2::LEFT_CENTER, &group.name, font, color);
                if header.clicked() {
                    *action = Some(Action::Collapse(group.id));
                }
                header.context_menu(|ui| {
                    if ui.button("New session").clicked() {
                        *action = Some(Action::NewSession(group.id));
                    }
                    if !group.drafts {
                        if ui.button("Rename").clicked() {
                            *action = Some(Action::Rename(group.id));
                        }
                        if ui.button("Delete").clicked() {
                            *action = Some(Action::Delete(group.id));
                        }
                    }
                });
                if !group.drafts && switch(ui, group.active, &group.name).clicked() {
                    *action = Some(Action::SetActive(group.id, !group.active));
                }
            });
            if let Some(error) = &group.error {
                let first = error.lines().next().unwrap_or_default();
                ui.label(RichText::new(format!("Cannot read the file: {first}")).small().color(theme::YELLOW))
                    .on_hover_text(error);
            }
            if !group.collapsed {
                for session in &group.sessions {
                    self.session_row(ui, group, session, names, action);
                }
                if group.sessions.is_empty() && group.error.is_none() {
                    let hint = if group.drafts { "New sessions appear here" } else { "Drag sessions here" };
                    ui.horizontal(|ui| {
                        ui.add_space(26.0);
                        ui.label(RichText::new(hint).small().color(theme::MUTED));
                    });
                }
            }
        });
        let area = ui.interact(section.response.rect, ui.scope_id().with(("drop", group.id)), Sense::hover());
        let foreign = |id: &Id| !group.sessions.iter().any(|s| s.id == *id);
        if area.dnd_hover_payload::<Id>().is_some_and(|id| foreign(&id)) {
            ui.painter().set(background, egui::Shape::rect_filled(area.rect, 8.0, theme::CONTROL));
        }
        if let Some(id) = area.dnd_release_payload::<Id>().filter(|id| foreign(id)) {
            *action = Some(Action::Move { session: *id, to: group.id });
        }
    }

    fn session_row(
        &self,
        ui: &mut egui::Ui,
        group: &Group,
        session: &Session,
        names: &[(Id, String)],
        action: &mut Option<Action>,
    ) {
        let selected = self.current() == Some(session.id);
        let status = session.status();
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click_and_drag());
        let name = &session.saved.name;
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, name));
        response.dnd_set_drag_payload(session.id);
        let fill = if selected {
            theme::SELECTED
        } else if response.hovered() || response.has_focus() {
            theme::CONTROL
        } else {
            Color32::TRANSPARENT
        };
        let body = egui::TextStyle::Body.resolve(ui.style());
        let small = egui::TextStyle::Small.resolve(ui.style());
        ui.painter().rect_filled(rect, 8.0, fill);
        dot(ui.painter(), rect.left_center() + vec2(28.0, 0.0), &status);
        let (note, color) = match &status {
            Status::Waiting(_) => ("waiting", theme::YELLOW),
            Status::Stopped(_) => ("stopped", theme::YELLOW),
            _ => (session.saved.config.kind(), theme::MUTED),
        };
        let right = rect.right_center() - vec2(12.0, 0.0);
        let note = ui.painter().text(right, egui::Align2::RIGHT_CENTER, note, small, color);
        let room = rect.with_max_x(note.left() - 6.0);
        let left = rect.left_center() + vec2(42.0, 0.0);
        ui.painter().with_clip_rect(room).text(left, egui::Align2::LEFT_CENTER, name, body.clone(), theme::TEXT);
        if response.dragged() {
            if let Some(pointer) = ui.ctx().pointer_interact_pos() {
                let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("dragged-session"));
                let painter = ui.ctx().layer_painter(layer);
                let galley = painter.layout_no_wrap(name.clone(), body, theme::TEXT);
                let min = pointer + vec2(14.0, 4.0);
                let label = egui::Rect::from_min_size(min, galley.size() + vec2(20.0, 12.0));
                painter.rect_filled(label, 8.0, theme::SELECTED);
                painter.galley(min + vec2(10.0, 6.0), galley, theme::TEXT);
            }
        }
        if response.double_clicked() {
            *action = Some(Action::Keep(session.id));
        } else if response.clicked() {
            *action = Some(Action::Peek(session.id));
        }
        response.context_menu(|ui| {
            if let Some(place) = split_menu(ui, &self.layout, session.id, self.layout.front()) {
                *action = Some(Action::Split(session.id, place));
            }
            if ui.button("Duplicate").clicked() {
                *action = Some(Action::Duplicate(session.id));
            }
            if ui.button("Edit").clicked() {
                *action = Some(Action::Edit(session.id));
            }
            ui.menu_button("Move to", |ui| {
                for (to, name) in names.iter().filter(|(id, _)| *id != group.id) {
                    if ui.button(name).clicked() {
                        *action = Some(Action::Move { session: session.id, to: *to });
                    }
                }
            });
            if ui.button("Delete").clicked() {
                *action = Some(Action::Delete(session.id));
            }
        });
    }

    /// The tabs of a section. Returns where they are.
    fn tab_bar(&mut self, ui: &mut egui::Ui, section: u64) -> Vec<egui::Rect> {
        let mut open = None;
        let mut keep = None;
        let mut split = None;
        let mut close = None;
        let mut places = Vec::new();
        let Some(tabs) = self.layout.section(section) else { return places };
        // With one section only, there is nothing to tell apart.
        let marked = self.layout.front() == section && self.layout.sections().len() > 1;
        let sessions = || self.groups.iter().flat_map(|g| g.sessions.iter().map(move |s| (g, s)));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let whole = ui.available_width();
            for id in &tabs.tabs {
                let Some((group, session)) = sessions().find(|(_, s)| s.id == *id) else {
                    continue;
                };
                let selected = tabs.shown == Some(*id);
                let fill = if selected { theme::SELECTED } else { theme::PANEL };
                // The dot, the margins of the name and the cross.
                const AROUND: f32 = 18.0 + 24.0 + 28.0;
                let font = egui::TextStyle::Button.resolve(ui.style());
                let name = ui.painter().layout_no_wrap(session.saved.name.clone(), font, theme::TEXT);
                // A little more than the name, for the italics.
                let width = (name.size().x.ceil() + 2.0).min(whole - AROUND - 4.0);
                // A tab does not know that it needs another row, and would be squeezed at the end of this one.
                if ui.available_size_before_wrap().x < width + AROUND + 4.0 {
                    ui.end_row();
                }
                let shape = Frame::new().fill(fill).corner_radius(CornerRadius::same(8)).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let (rect, _) = ui.allocate_exact_size(vec2(18.0, 34.0), Sense::hover());
                    dot(ui.painter(), rect.center() + vec2(3.0, 0.0), &session.status());
                    let color = if selected { theme::TEXT } else { theme::MUTED };
                    let mut title = RichText::new(&session.saved.name).color(color);
                    if tabs.preview == Some(*id) {
                        title = title.italics();
                    }
                    let tab = Button::new(title).fill(Color32::TRANSPARENT).truncate().sense(Sense::click_and_drag());
                    let tab = ui.add_sized([width + 24.0, 34.0], tab);
                    tab.dnd_set_drag_payload(DraggedTab(*id));
                    if tab.double_clicked() {
                        keep = Some(*id);
                    } else if tab.clicked() {
                        open = Some(*id);
                    }
                    tab.context_menu(|ui| {
                        if let Some(place) = split_menu(ui, &self.layout, *id, section) {
                            split = Some((*id, place));
                        }
                        if ui.button("Close").clicked() {
                            close = Some(*id);
                        }
                    });
                    let hint = if group.active {
                        format!("Close, and stay connected ({SHORTCUT_NAME}W)")
                    } else {
                        format!("Close and disconnect ({SHORTCUT_NAME}W)")
                    };
                    let x = ui.add_sized([28.0, 34.0], quiet("×")).on_hover_text(hint);
                    if x.clicked() || tab.middle_clicked() {
                        close = Some(*id);
                    }
                });
                let rect = shape.response.rect;
                if marked && selected {
                    let line = rect.shrink2(vec2(10.0, 0.0));
                    ui.painter().hline(line.x_range(), rect.bottom() - 1.0, egui::Stroke::new(2.0, theme::PINK));
                }
                places.push(rect);
            }
        });
        if let Some(id) = open {
            self.open(id);
        }
        if let Some(id) = keep {
            self.layout.keep(id);
        }
        if let Some((id, place)) = split {
            self.put(id, section, place);
        }
        if let Some(id) = close {
            self.close(id);
        }
        places
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let Some(current) = self.current() else { return };
        let rival = self.rivals(current).first().map(|s| s.saved.name.clone());
        let Some(session) = self.session(current) else { return };
        let status = session.status();
        let mut toggled = false;
        let mut connect = false;
        let mut show_log = None;
        let mut find = false;
        // The history gives way to the state of the session.
        let roomy = ui.available_width() > 600.0;
        ui.horizontal(|ui| {
            let (label, color) = match &status {
                Status::Connected => ("Connected".to_owned(), theme::TEXT),
                Status::Disconnected => {
                    let label = rival.map_or("Not connected".to_owned(), |name| format!("Port used by {name}"));
                    (label, theme::MUTED)
                }
                Status::Waiting(reason) if help::link(reason).is_some() => (reason.clone(), theme::YELLOW),
                Status::Waiting(reason) => (format!("Waiting: {reason}"), theme::YELLOW),
                Status::Stopped(halt) => (halt.message.clone(), theme::YELLOW),
            };
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let connected = session.is_live();
                let text = if connected { "Disconnect" } else { "Connect" };
                if ui.add(Button::new(text).fill(Color32::TRANSPARENT)).clicked() {
                    if connected {
                        session.connection = None;
                    } else {
                        connect = true;
                    }
                    toggled = true;
                }
                ui.scope(|ui| {
                    ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                    let color = if session.log { theme::PINK } else { theme::MUTED };
                    let label = if session.log { "Logging" } else { "Log" };
                    ui.menu_button(RichText::new(label).color(color), |ui| {
                        ui.checkbox(&mut session.log, "Save to file")
                            .on_hover_text("One file per day, with the time of each line");
                        if ui.button("Show file").clicked() {
                            show_log = Some(session.id);
                        }
                    });
                });
                if session.saved.config.line_ending().is_some() {
                    let hint = "Show the bytes received, as hexadecimal numbers";
                    if toggle(ui, session.hex, "Hex").on_hover_text(hint).clicked() {
                        session.hex = !session.hex;
                        toggled = true;
                    }
                }
                if !session.saved.config.is_shell() && !session.hex {
                    let hint = "Show when each line came, on the clock of this PC";
                    if toggle(ui, session.times, "Time").on_hover_text(hint).clicked() {
                        session.times = !session.times;
                        toggled = true;
                    }
                }
                if ui.add(quiet("Clear")).on_hover_text("Forget the output. Saved logs stay").clicked() {
                    session.terminal.lock().unwrap().clear();
                    toggled = true;
                }
                find = ui.add(quiet("Find")).on_hover_text(format!("Search the output ({SHORTCUT_NAME}F)")).clicked();
                if roomy {
                    history_bar(ui, session.terminal.lock().unwrap().held());
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    if roomy {
                        ui.label(RichText::new(session.saved.config.summary()).color(theme::MUTED));
                    } else if ui.available_width() < 40.0 {
                        return;
                    }
                    if help::link(&label).is_some() {
                        ui.label(RichText::new(&label).color(color));
                        help_link(ui, &label, false);
                    } else {
                        // Long reasons are cut, and shown whole under the pointer.
                        ui.add(egui::Label::new(RichText::new(label).color(color)).truncate());
                    }
                });
            });
        });
        self.focus_terminal |= toggled;
        if connect {
            self.connect(current);
        }
        if find {
            self.find();
        }
        if let Some(id) = show_log {
            self.show_log(id);
        }
    }

    /// A line to send to the device.
    fn send_bar(&mut self, ui: &mut egui::Ui, id: Id) {
        let blocked = self.dialog.is_some();
        let Some(session) = self.session(id) else { return };
        let Some(mut ending) = session.saved.config.line_ending() else {
            return;
        };
        let connection = session.connection.as_ref().filter(|c| c.status() == Status::Connected);
        let readable = connection.is_none_or(Connection::accepts_input);
        let input = &mut session.input;
        let field = send_field_id(id);
        if ui.memory(|m| m.has_focus(field)) && !blocked {
            let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
            let (up, down) = (pressed(Key::ArrowUp), pressed(Key::ArrowDown));
            if up || down {
                let step = if up { input.recalled + 1 } else { input.recalled.saturating_sub(1) };
                input.recalled = step.min(input.sent.len());
                input.text = match input.recalled {
                    0 => String::new(),
                    n => input.sent[input.sent.len() - n].clone(),
                };
                let end = egui::text::CCursor::new(input.text.chars().count());
                let mut state = egui::TextEdit::load_state(ui.ctx(), field).unwrap_or_default();
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(ui.ctx(), field);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let clicked = ui.add_enabled(connection.is_some() && readable, Button::new("Send")).clicked();
            // On a narrow side, the line to write comes first.
            let roomy = ui.available_width() > 320.0;
            if roomy {
                ui.allocate_ui(vec2(104.0, 34.0), |ui| {
                    choice(ui, "line-ending", &mut ending, &LINE_ENDINGS.map(|(v, n)| (v, n.into())));
                });
            }
            if let SessionConfig::Serial(config) = &session.saved.config
                && roomy
            {
                let by_hand = config.flow_control != serialport::FlowControl::Hardware;
                line_buttons(ui, connection, by_hand);
            }
            let hint = if readable { "Write a line to send" } else { "The firmware reads no input on this channel" };
            let edit = egui::TextEdit::singleline(&mut input.text)
                .id(field)
                .hint_text(hint)
                .margin(Margin::symmetric(10, 8))
                .desired_width(f32::INFINITY);
            let edit = ui.add_enabled(readable, edit);
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            if (clicked || enter) && !blocked {
                edit.request_focus();
                if let Some(connection) = connection {
                    connection.send(format!("{}{}", input.text, ending.text()).into_bytes());
                    let line = std::mem::take(&mut input.text);
                    if !line.is_empty() && input.sent.last() != Some(&line) {
                        input.sent.push(line);
                    }
                    input.recalled = 0;
                }
            }
        });
        self.set_line_ending(id, ending);
    }

    fn set_line_ending(&mut self, id: Id, ending: LineEnding) {
        if let Some(mut config) = self.session(id).map(|s| s.saved.config.clone()) {
            config.set_line_ending(ending);
            self.set_config(id, config);
        }
    }

    /// Saves settings that do not need a new connection. Returns whether they changed.
    fn set_config(&mut self, id: Id, config: SessionConfig) -> bool {
        if self.session(id).is_none_or(|s| s.saved.config == config) {
            return false;
        }
        let Some(group) = self.group_of(id).map(|g| g.id) else { return false };
        if !self.can_edit(group) {
            return false;
        }
        // Reloading may have removed it.
        let Some(session) = self.session(id) else { return false };
        session.saved.config = config;
        self.save(group);
        true
    }

    fn sections(&mut self, ui: &mut egui::Ui) {
        let area = ui.max_rect();
        let (sections, handles) = self.layout.arrange(area);
        for (section, area) in sections {
            self.section(ui, section, area);
        }
        for handle in handles {
            let id = ui.scope_id().with(("split", handle.split));
            let drag = ui.interact(handle.rect, id, Sense::drag());
            let cursor =
                if handle.beside { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::ResizeVertical };
            let drag = drag.on_hover_and_drag_cursor(cursor);
            let color = if drag.hovered() || drag.dragged() { theme::BORDER } else { theme::CONTROL };
            // Thinner than what can be dragged.
            let line = handle.rect.shrink2(if handle.beside { vec2(2.0, 0.0) } else { vec2(0.0, 2.0) });
            ui.painter().rect_filled(handle.rect, 0.0, theme::PANEL);
            ui.painter().rect_filled(line, 0.0, color);
            if let Some(pointer) = drag.interact_pointer_pos().filter(|_| drag.dragged()) {
                let at = (pointer - handle.area.min) / handle.area.size();
                self.layout.set_ratio(handle.split, if handle.beside { at.x } else { at.y });
            }
        }
    }

    fn section(&mut self, ui: &mut egui::Ui, section: u64, area: egui::Rect) {
        // Something drawn before may have closed it.
        if self.layout.section(section).is_none() {
            return;
        }
        let mut pressed = None;
        if self.layout.front() != section && self.dialog.is_none() {
            pressed = ui.input(|i| i.pointer.any_pressed().then(|| i.pointer.interact_pos()).flatten());
            pressed = pressed.filter(|p| area.contains(*p) && ui.ctx().layer_id_at(*p) == Some(ui.layer_id()));
            if pressed.is_some() {
                self.layout.focus(section);
            }
        }
        let panel = Frame::new().fill(theme::PANEL);
        let mut tabs = Vec::new();
        let mut bar = area.with_max_y(area.top());
        let builder = egui::UiBuilder::new().id_salt(("section", section)).max_rect(area);
        ui.scope_builder(builder, |ui| {
            ui.set_clip_rect(area.intersect(ui.clip_rect()));
            if !self.layout.is_empty() {
                let frame = panel.inner_margin(Margin::symmetric(8, 8));
                let panel = Panel::top("tabs").show_separator_line(false).frame(frame);
                let shown = panel.show(ui, |ui| tabs = self.tab_bar(ui, section));
                bar = shown.response.rect;
            }
        });
        if pressed.is_some_and(|p| bar.contains(p)) {
            // Elsewhere, what is under the pointer takes the keyboard.
            self.focus_terminal = true;
        }
        let below = area.with_min_y(bar.bottom());
        match self.layout.section(section).and_then(|s| s.shown) {
            Some(id) => self.pane(ui, id, below),
            None if self.layout.is_empty() => {
                let builder = egui::UiBuilder::new().max_rect(below.shrink2(vec2(16.0, 12.0)));
                ui.scope_builder(builder, |ui| self.nothing_open(ui));
            }
            None => {}
        }
        self.drop_on(ui, section, bar, &tabs, below);
    }

    /// Takes a dragged session: among the tabs, or on the side of the section where it is dropped.
    fn drop_on(&mut self, ui: &egui::Ui, section: u64, bar: egui::Rect, tabs: &[egui::Rect], below: egui::Rect) {
        let ctx = ui.ctx().clone();
        let tab = egui::DragAndDrop::payload::<DraggedTab>(&ctx).map(|tab| tab.0);
        let Some(id) = tab.or(egui::DragAndDrop::payload::<Id>(&ctx).map(|id| *id)) else { return };
        let Some(pointer) = ctx.pointer_interact_pos() else { return };
        let (place, mark) = if bar.contains(pointer) {
            // The first tab after the pointer, reading the rows.
            let after = |t: &egui::Rect| pointer.y < t.top() || (pointer.y <= t.bottom() && pointer.x < t.center().x);
            let at = tabs.iter().position(after).unwrap_or(tabs.len());
            let edge = match (tabs.get(at), tabs.last()) {
                (Some(next), _) => next.left_top() - vec2(3.0, 0.0),
                (None, Some(last)) => last.right_top() + vec2(1.0, 0.0),
                (None, None) => bar.left_top(),
            };
            (Place::Tab(at), egui::Rect::from_min_size(edge, vec2(2.0, 34.0)))
        } else if below.contains(pointer) {
            let at = (pointer - below.min) / below.size();
            let center = below.center();
            let sides = [
                (at.x, Place::Left, below.with_max_x(center.x)),
                (1.0 - at.x, Place::Right, below.with_min_x(center.x)),
                (at.y, Place::Above, below.with_max_y(center.y)),
                (1.0 - at.y, Place::Below, below.with_min_y(center.y)),
            ];
            let nearest = sides.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).unwrap();
            // In the middle, it joins the other tabs.
            if nearest.0 < 0.3 { (nearest.1, nearest.2) } else { (Place::Tab(tabs.len()), below) }
        } else {
            return;
        };
        if !self.layout.can_put(id, section, place) {
            return;
        }
        let color = if bar.contains(pointer) { theme::PINK } else { theme::PINK.gamma_multiply(0.15) };
        let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop-place"));
        ctx.layer_painter(layer).rect_filled(mark, 0.0, color);
        if ctx.input(|i| i.pointer.any_released()) {
            egui::DragAndDrop::clear_payload(&ctx);
            self.put(id, section, place);
        }
    }

    /// A session, with its field to send lines.
    fn pane(&mut self, ui: &mut egui::Ui, id: Id, area: egui::Rect) {
        // The same wherever the session is moved.
        let builder = egui::UiBuilder::new().id_salt(("pane", id)).max_rect(area);
        ui.scope_builder(builder, |ui| {
            ui.set_clip_rect(area.intersect(ui.clip_rect()));
            if self.session(id).is_some_and(|s| s.saved.config.line_ending().is_some()) {
                Panel::bottom("send")
                    .show_separator_line(false)
                    .frame(Frame::new().fill(theme::PANEL).inner_margin(Margin {
                        left: 12,
                        right: 12,
                        top: 8,
                        bottom: 2,
                    }))
                    .show(ui, |ui| self.send_bar(ui, id));
            }
            egui::CentralPanel::default()
                .frame(Frame::new().fill(theme::BG).inner_margin(Margin::symmetric(16, 12)))
                .show(ui, |ui| self.content(ui, id));
        });
    }

    fn nothing_open(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.38);
            ui.label(RichText::new("No open sessions").size(18.0));
            ui.add_space(8.0);
            if ui.add(primary("New session")).clicked() {
                self.new_session_form(self.drafts());
            }
        });
    }

    fn content(&mut self, ui: &mut egui::Ui, id: Id) {
        // While a dialog is open the keyboard belongs to it.
        let blocked = self.dialog.is_some();
        let front = self.current() == Some(id);
        let mut focus = self.focus_terminal && front && !blocked;
        let Some(session) = self.session(id) else { return };
        if let SessionConfig::Modbus(config) = &session.saved.config {
            let (id, connected) = (session.id, session.status() == Status::Connected);
            let show = |ui: &mut egui::Ui| session.modbus.show(ui, config, connected, &session.terminal);
            let config = ui.push_id(id, show).inner;
            self.focus_terminal &= blocked || !front;
            if self.set_config(id, SessionConfig::Modbus(config.clone())) {
                self.session(id).unwrap().modbus.apply(&config);
            }
            return;
        }
        if session.hex {
            ui.push_id((id, "hex"), |ui| session.terminal.lock().unwrap().bytes.show(ui));
            self.focus_terminal &= blocked || !front;
            return;
        }
        let typed = ui.push_id(session.id, |ui| session.terminal.lock().unwrap().show(ui, &mut focus)).inner;
        if !typed.is_empty() && !blocked {
            if let Some(connection) = &session.connection {
                connection.send(typed);
            }
        }
        if front && !blocked {
            self.focus_terminal = focus;
        }
    }

    /// Connects after an answer. Without a new secret, the one in use stays.
    fn reconnect(&mut self, id: Id, secret: Option<String>) {
        if let Some(session) = self.session(id) {
            session.secret = secret.or(session.secret.take());
            self.connect(id);
        }
    }

    /// Asks what the session in front needs to connect, once per attempt.
    fn ask_questions(&mut self) {
        let Some(session) = self.current().and_then(|id| self.session(id)).filter(|s| !s.asked) else {
            return;
        };
        let Status::Stopped(halt) = session.status() else { return };
        session.asked = true;
        let session = session.id;
        self.dialog = match halt.ask {
            Some(Ask::Secret { name, label }) => {
                let (message, text) = (halt.message, String::new());
                Some(Dialog::Secret { session, name, label, message, text, remember: true })
            }
            Some(Ask::Trust { host, port, fingerprint, key }) => {
                Some(Dialog::Trust { session, host, port, fingerprint, key })
            }
            None => None,
        };
    }

    fn show_dialog(&mut self) {
        if self.dialog.is_none() {
            self.ask_questions();
        }
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let names: Vec<_> = self.groups.iter().map(|g| (g.id, g.name.clone())).collect();
        match dialogs::show(&self.ctx, dialog, &names) {
            Answer::None => {}
            Answer::Cancel => {
                self.dialog = None;
                self.focus_terminal = true;
            }
            Answer::Accept => {
                self.focus_terminal = true;
                match self.dialog.take().unwrap() {
                    Dialog::Session(form) => self.submit_session(form),
                    Dialog::Collection { rename, name } => self.submit_collection(rename, name.trim().to_owned()),
                    Dialog::Delete { target, .. } => self.delete(target),
                    Dialog::Secret { session, name, text, remember, .. } => {
                        let saved = self.local.save_secret(&name, remember.then_some(&text));
                        if let Err(e) = saved {
                            self.notice = Some(format!("Cannot save the password: {e}"));
                        }
                        self.reconnect(session, Some(text));
                    }
                    Dialog::Trust { session, host, port, key, .. } => match self.local.trust(&host, port, &key) {
                        Ok(()) => self.reconnect(session, None),
                        Err(e) => self.notice = Some(format!("Cannot save the key of the server: {e}")),
                    },
                }
            }
        }
    }

    fn draw(&mut self, ui: &mut egui::Ui) {
        let focused = self.ctx.input(|i| i.focused);
        if focused && !self.had_focus && self.dialog.is_none() {
            self.sync_from_disk();
        }
        self.had_focus = focused;
        self.update_logs();
        self.shortcuts();
        let panel = Frame::new().fill(theme::PANEL);
        Panel::left("sidebar")
            .exact_size(270.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(panel.inner_margin(Margin::same(12)))
            .show(ui, |ui| self.sidebar(ui));
        if !self.layout.is_empty() {
            Panel::bottom("status")
                .show_separator_line(false)
                .frame(panel.inner_margin(Margin::symmetric(16, 3)))
                .show(ui, |ui| self.status_bar(ui));
        }
        if let Some(notice) = self.notice.clone() {
            Panel::bottom("notice")
                .show_separator_line(false)
                .frame(Frame::new().fill(theme::SELECTED).inner_margin(Margin::symmetric(16, 6)))
                .show(ui, |ui| {
                    if ui.button("Dismiss").clicked() {
                        self.notice = None;
                    }
                    ui.label(RichText::new(notice).color(theme::YELLOW));
                });
        }
        egui::CentralPanel::default().frame(Frame::new().fill(theme::BG)).show(ui, |ui| self.sections(ui));
        self.show_dialog();
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.draw(ui);
    }
}

/// Entries that split a section to show a session in a new one.
fn split_menu(ui: &mut egui::Ui, layout: &Sections, id: Id, section: u64) -> Option<Place> {
    let mut chosen = None;
    if layout.can_put(id, section, Place::Right) {
        for (name, place) in [("Split right", Place::Right), ("Split down", Place::Below)] {
            if ui.button(name).clicked() {
                chosen = Some(place);
            }
        }
    }
    chosen
}

/// Buttons for the control lines of a serial port, which reset many boards.
fn line_buttons(ui: &mut egui::Ui, connection: Option<&Connection>, rts_by_hand: bool) {
    let mut lines = connection.map(Connection::lines).unwrap_or_default();
    let before = lines;
    // What a system does with the lines when it opens a port.
    let on_by_default = cfg!(unix);
    for (name, line, enabled) in [("RTS", &mut lines.rts, rts_by_hand), ("DTR", &mut lines.dtr, true)] {
        let on = connection.is_some() && line.unwrap_or(on_by_default);
        ui.add_enabled_ui(enabled && connection.is_some(), |ui| {
            let button = toggle(ui, on, name);
            let button = button.on_hover_text(format!("{name} is {}", if on { "on" } else { "off" }));
            if button.on_disabled_hover_text("Needs a connection, and RTS no RTS/CTS flow control").clicked() {
                *line = Some(!on);
            }
        });
    }
    if let Some(connection) = connection.filter(|_| lines != before) {
        connection.set_lines(lines);
    }
}

/// How full the history of a terminal is.
fn history_bar(ui: &mut egui::Ui, held: usize) {
    const BAR: egui::Vec2 = egui::vec2(40.0, 4.0);
    const GAP: f32 = 6.0;
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text = |text: String| ui.painter().layout_no_wrap(text, font.clone(), theme::MUTED);
    // Always as wide as the longest text, so that nothing moves while it grows.
    let widest = text("100%".to_owned()).size();
    let text = text(format!("{}%", held * 100 / HISTORY));
    let size = egui::vec2(BAR.x + GAP + widest.x, widest.y);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let track = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.center().y - BAR.y / 2.0), BAR);
    ui.painter().rect_filled(track, 2.0, theme::BORDER);
    if held > 0 {
        // Never narrower than its round ends.
        let width = (BAR.x * held as f32 / HISTORY as f32).max(BAR.y);
        let filled = egui::Rect::from_min_size(track.min, egui::vec2(width, BAR.y));
        ui.painter().rect_filled(filled, 2.0, theme::MUTED);
    }
    ui.painter().galley(egui::pos2(track.right() + GAP, rect.top()), text, theme::MUTED);
    response.on_hover_ui(|ui| {
        ui.label(format!("History: {held} of {HISTORY} rows"));
        if held == HISTORY {
            ui.label("New output replaces the oldest rows");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::Port;
    use crate::serial::SerialConfig;
    use crate::storage::tests::TempDir;
    use std::collections::VecDeque;
    use std::fs;
    use std::io::{self, ErrorKind, Read, Write};
    use std::path::Path;
    use std::time::{Duration, Instant};

    /// Sends back what it receives, like a device with echo.
    #[derive(Default)]
    struct Echo(VecDeque<u8>);

    impl Port for Echo {}

    impl Read for Echo {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                std::thread::sleep(Duration::from_millis(1));
                return Err(ErrorKind::TimedOut.into());
            }
            self.0.read(buf)
        }
    }

    impl Write for Echo {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.write(buf)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    /// COM250 does not exist, so real connections to it keep waiting.
    fn saved(name: &str) -> SavedSession {
        SavedSession {
            name: name.into(),
            config: SessionConfig::Serial(SerialConfig { port: "COM250".into(), ..Default::default() }),
        }
    }

    fn tabs(app: &App) -> Vec<Id> {
        app.layout.sections().iter().flat_map(|s| s.tabs.clone()).collect()
    }

    fn app(root: &Path) -> App {
        App::new(&egui::Context::default(), Some(root.to_owned()), Local::isolated(root))
    }

    fn collection(app: &mut App, name: &str) -> Id {
        app.submit_collection(None, name.into());
        app.groups.iter().find(|g| g.name == name).unwrap().id
    }

    fn create(app: &mut App, group: Id, name: &str) -> Id {
        let mut form = SessionForm::new(group);
        form.fill(saved(name));
        app.submit_session(form);
        app.current().unwrap()
    }

    fn connect_echo(app: &mut App, id: Id) {
        let session = app.session(id).unwrap();
        let open = || Ok(Box::new(Echo::default()) as Box<dyn Port>);
        session.connection =
            Some(Connection::start(session.terminal.clone(), open, crate::connection::RETRY_LOCAL, || {}));
        wait("connect", || app.session(id).unwrap().status() == Status::Connected);
    }

    fn wait(what: &str, mut condition: impl FnMut() -> bool) {
        let start = Instant::now();
        while !condition() {
            assert!(start.elapsed() < Duration::from_secs(5), "timed out: {what}");
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn names(app: &App) -> Vec<(String, Vec<String>)> {
        app.groups.iter().map(|g| (g.name.clone(), g.sessions.iter().map(|s| s.saved.name.clone()).collect())).collect()
    }

    #[test]
    fn everything_is_there_after_a_restart() {
        let dir = TempDir::new();
        let mut first = app(&dir.0);
        let bench = collection(&mut first, "Test bench");
        create(&mut first, bench, "sensor");
        let drafts = first.drafts();
        create(&mut first, drafts, "quick");
        assert!(dir.0.join("collections/Test bench.toml").exists());

        let second = app(&dir.0);
        assert_eq!(names(&second), names(&first));
        assert_eq!(names(&second)[0], ("Test bench".into(), vec!["sensor".into()]));
        assert!(second.layout.is_empty());
        assert!(second.groups[0].sessions[0].connection.is_none());
    }

    #[test]
    fn active_collections_connect_in_the_background_after_a_restart() {
        let dir = TempDir::new();
        let mut first = app(&dir.0);
        let bench = collection(&mut first, "Test bench");
        create(&mut first, bench, "sensor");
        first.set_active(bench, true);
        // The shared file does not say that it is active on this PC.
        assert!(!fs::read_to_string(dir.0.join("collections/Test bench.toml")).unwrap().contains("active"));

        let mut second = app(&dir.0);
        assert!(second.groups[0].active && second.layout.is_empty());
        let status = || Status::Waiting("COM250 not found".into());
        wait("retry", || second.groups[0].sessions[0].status() == status());
        let id = second.groups[0].id;
        second.set_active(id, false);
        assert_eq!(second.groups[0].sessions[0].status(), Status::Disconnected);
        assert!(!app(&dir.0).groups[0].active);
    }

    #[test]
    fn turning_off_disconnects_all_sessions() {
        let dir = TempDir::new();
        let mut app = app(&dir.0);
        let bench = collection(&mut app, "Test bench");
        let id = create(&mut app, bench, "sensor");
        connect_echo(&mut app, id);
        app.set_active(bench, true);
        assert_eq!(app.session(id).unwrap().status(), Status::Connected);
        app.set_active(bench, false);
        assert_eq!(app.session(id).unwrap().status(), Status::Disconnected);
    }

    #[test]
    fn one_session_at_a_time_has_the_port() {
        let dir = TempDir::new();
        let mut first = app(&dir.0);
        let bench = collection(&mut first, "Test bench");
        // All on the same port.
        let ids = ["a", "b", "c"].map(|name| create(&mut first, bench, name));
        let live = |app: &App| -> Vec<String> {
            let sessions = app.groups.iter().flat_map(|g| &g.sessions);
            sessions.filter(|s| s.is_live()).map(|s| s.saved.name.clone()).collect()
        };
        // The last one created was the last one asked for.
        assert_eq!(live(&first), ["c"]);
        // Auto does not take the port from it.
        first.set_active(bench, true);
        assert_eq!(live(&first), ["c"]);
        // The user does.
        first.connect(ids[1]);
        assert_eq!(live(&first), ["b"]);
        assert_eq!(first.rivals(ids[0])[0].saved.name, "b");
        // A port freed by hand stays free.
        first.session(ids[1]).unwrap().connection = None;
        first.sync_from_disk();
        first.update_logs();
        assert!(live(&first).is_empty() && first.rivals(ids[0]).is_empty());
        first.set_active(bench, false);
        first.set_active(bench, true);
        assert_eq!(live(&first), ["a"]);
        first.set_active(bench, false);
        assert!(live(&first).is_empty());

        // After a restart too, the first one of the list has it.
        first.set_active(bench, true);
        drop(first);
        assert_eq!(live(&app(&dir.0)), ["a"]);
    }

    #[test]
    fn closing_a_tab_disconnects_only_outside_active_collections() {
        let dir = TempDir::new();
        let mut app = app(&dir.0);
        let bench = collection(&mut app, "Test bench");
        let id = create(&mut app, bench, "sensor");
        connect_echo(&mut app, id);
        app.set_active(bench, true);
        app.close(id);
        assert!(app.layout.is_empty());
        assert_eq!(app.session(id).unwrap().status(), Status::Connected);

        app.set_active(bench, false);
        app.open(id);
        app.close(id);
        assert_eq!(app.session(id).unwrap().status(), Status::Disconnected);
    }

    #[test]
    fn auto_starts_shells_but_not_again_after_their_end() {
        let dir = TempDir::new();
        let mut app = app(&dir.0);
        let bench = collection(&mut app, "Test bench");
        let config = SessionConfig::Shell(crate::shell::ShellConfig::default());
        let id = app.add_session(bench, SavedSession { name: "local".into(), config });
        app.save(bench);
        app.set_active(bench, true);
        wait("start", || app.session(id).unwrap().status() == Status::Connected);
        app.session(id).unwrap().connection.as_ref().unwrap().send(b"exit\r".to_vec());
        let start = Instant::now();
        while app.session(id).unwrap().is_live() {
            assert!(start.elapsed() < Duration::from_secs(20), "the shell does not end");
            std::thread::sleep(Duration::from_millis(20));
        }
        app.sync_from_disk();
        assert!(!app.session(id).unwrap().is_live());
    }

    #[test]
    fn moving_keeps_the_connection_and_updates_both_files() {
        let dir = TempDir::new();
        let mut first = app(&dir.0);
        let bench = collection(&mut first, "Test bench");
        let drafts = first.drafts();
        let id = create(&mut first, drafts, "quick");
        connect_echo(&mut first, id);
        first.move_session(id, bench);
        assert_eq!(first.session(id).unwrap().status(), Status::Connected);
        let expected = [("Test bench".to_owned(), vec!["quick".to_owned()]), ("Drafts".to_owned(), vec![])];
        assert_eq!(names(&first), expected);
        assert_eq!(names(&app(&dir.0)), expected);
    }

    #[test]
    fn moving_into_an_active_collection_connects() {
        let dir = TempDir::new();
        let mut app = app(&dir.0);
        let bench = collection(&mut app, "Test bench");
        app.set_active(bench, true);
        let drafts = app.drafts();
        let id = create(&mut app, drafts, "quick");
        app.close(id);
        app.move_session(id, bench);
        assert!(app.session(id).unwrap().connection.is_some());
    }

    #[test]
    fn broken_files_are_never_overwritten() {
        let dir = TempDir::new();
        let file = dir.0.join("collections/Lab.toml");
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "<<<<<<< HEAD\n").unwrap();
        let mut app = app(&dir.0);
        let lab = app.groups[0].id;
        assert!(app.groups[0].error.is_some());
        let mut form = SessionForm::new(lab);
        form.fill(saved("sensor"));
        app.submit_session(form);
        assert!(app.notice.is_some() && app.dialog.is_some());
        app.delete(lab);
        assert_eq!(fs::read_to_string(&file).unwrap(), "<<<<<<< HEAD\n");

        fs::write(&file, "").unwrap();
        app.sync_from_disk();
        assert!(app.groups[0].error.is_none());
    }

    #[test]
    fn outside_changes_win_over_stale_edits() {
        let dir = TempDir::new();
        let mut app = app(&dir.0);
        let lab = collection(&mut app, "Lab");
        let id = create(&mut app, lab, "sensor");
        connect_echo(&mut app, id);
        let theirs = storage::serialize([&saved("sensor"), &saved("from git")].into_iter());
        let file = dir.0.join("collections/Lab.toml");
        fs::write(&file, &theirs).unwrap();
        app.delete(id);
        assert_eq!(fs::read_to_string(&file).unwrap(), theirs);
        assert_eq!(names(&app)[0].1, ["sensor", "from git"]);
        assert_eq!(app.session(id).unwrap().status(), Status::Connected);

        fs::remove_file(&file).unwrap();
        app.sync_from_disk();
        assert_eq!(app.groups.len(), 1);
        assert!(app.layout.is_empty());
    }

    #[test]
    fn renaming_keeps_sessions_and_active_state() {
        let dir = TempDir::new();
        let mut first = app(&dir.0);
        let lab = collection(&mut first, "Lab");
        create(&mut first, lab, "sensor");
        first.set_active(lab, true);
        first.submit_collection(Some(lab), "Field".into());
        first.submit_collection(Some(lab), "field".into());
        let second = app(&dir.0);
        assert_eq!(names(&second)[0], ("field".into(), vec!["sensor".into()]));
        assert!(second.groups[0].active);
        assert_eq!(second.groups.len(), 2);
    }

    #[test]
    fn unreadable_settings_are_left_alone() {
        let dir = TempDir::new();
        fs::write(dir.0.join("settings.toml"), "active = 3").unwrap();
        let mut app = app(&dir.0);
        let lab = collection(&mut app, "Lab");
        app.set_active(lab, true);
        assert_eq!(fs::read_to_string(dir.0.join("settings.toml")).unwrap(), "active = 3");
    }

    #[test]
    fn collections_can_live_in_another_folder() {
        let (dir, shared) = (TempDir::new(), TempDir::new());
        fs::write(shared.0.join("Team.toml"), storage::serialize([&saved("sensor")].into_iter())).unwrap();
        let mut first = app(&dir.0);
        collection(&mut first, "Lab");
        first.change_folder(shared.0.clone());
        assert_eq!(names(&first)[0].0, "Team");
        assert_eq!(names(&app(&dir.0)), names(&first));
        assert!(dir.0.join("collections/Lab.toml").exists());
    }

    #[test]
    fn rtt_over_tcp_works_both_ways_and_reconnects() {
        use crate::rtt::{Link, RttConfig};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        // By name, as users write it: servers often do not listen on IPv6.
        let server = format!("localhost:{}", listener.local_addr().unwrap().port());
        let config = RttConfig { link: Link::Tcp, server, ..Default::default() };
        let dir = TempDir::new();
        let mut app = app(&dir.0);
        let drafts = app.drafts();
        let mut form = SessionForm::new(drafts);
        form.fill(SavedSession { name: String::new(), config: SessionConfig::Rtt(config.clone()) });
        app.submit_session(form);
        let id = app.current().unwrap();
        assert_eq!(app.session(id).unwrap().saved.name, config.server);

        for round in ["first", "second"] {
            let (mut target, _) = listener.accept().unwrap();
            target.write_all(format!("{round} boot\n").as_bytes()).unwrap();
            target.write_all(b"\xff1hot\n").unwrap();
            let session = app.session(id).unwrap();
            let text = || session.terminal.lock().unwrap().text();
            wait(round, || text().contains(&format!("{round} boot\n[1] hot")));
            session.connection.as_ref().unwrap().send(b"help\r".to_vec());
            let mut received = [0; 5];
            target.read_exact(&mut received).unwrap();
            assert_eq!(&received, b"help\r");
        }
    }

    // The interface, driven without a window.

    struct Harness {
        app: App,
        id: Id,
        time: f64,
    }

    impl Harness {
        fn new() -> Self {
            let mut app = App::new(&egui::Context::default(), None, Local::isolated(Path::new("no-such-folder")));
            app.add_group("Lab".into(), None, false);
            let drafts = app.drafts();
            let id = app.add_session(drafts, saved("device"));
            app.open(id);
            connect_echo(&mut app, id);
            let mut harness = Self { app, id, time: 0.0 };
            harness.frame(vec![]);
            harness.frame(vec![]);
            harness
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.time += 0.02;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, 600.0))),
                time: Some(self.time),
                focused: true,
                events,
                ..Default::default()
            };
            let ctx = self.app.ctx.clone();
            let mut output = ctx.run_ui(input, |ui| self.app.draw(ui));
            output.textures_delta.clear();
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) {
            self.frame(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
        }

        fn text(&mut self, text: &str) {
            self.frame(vec![egui::Event::Text(text.into())]);
        }

        fn button(&mut self, pos: egui::Pos2, pressed: bool) {
            let button = egui::PointerButton::Primary;
            self.frame(vec![egui::Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }]);
        }

        fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(from)]);
            self.button(from, true);
            for t in [0.25, 0.5, 0.75, 1.0, 1.0] {
                self.frame(vec![egui::Event::PointerMoved(from + (to - from) * t)]);
            }
            self.button(to, false);
            self.frame(vec![]);
        }

        fn click(&mut self, pos: egui::Pos2) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.button(pos, true);
            self.button(pos, false);
            self.frame(vec![]);
        }

        fn wait_screen(&mut self, what: &str, condition: impl Fn(&str) -> bool) {
            let id = self.id;
            wait(what, || condition(&self.app.session(id).unwrap().terminal.lock().unwrap().text()));
        }
    }

    // Row centers in a 1000x600 window: Lab header, its hint, Drafts header, the session.
    const LAB: egui::Pos2 = egui::pos2(60.0, 76.0);
    const LAB_SWITCH: egui::Pos2 = egui::pos2(238.0, 76.0);

    #[test]
    fn new_session_takes_the_keyboard() {
        let mut h = Harness::new();
        h.text("ls @#[]{}è");
        h.wait_screen("echo", |s| s.starts_with("ls @#[]{}è"));
    }

    #[test]
    fn an_update_that_fails_is_explained_and_can_be_repeated() {
        let mut h = Harness::new();
        h.app.updates.set(State::Available("9.9.9".into()));
        h.frame(vec![]);
        // Tests are not an installed copy, so nothing is downloaded.
        h.click(egui::pos2(60.0, 532.0));
        wait("the failure", || !h.app.updates.started());
        h.frame(vec![]);
        assert!(h.app.notice.as_ref().is_some_and(|n| n.starts_with("Cannot update from here")), "{:?}", h.app.notice);
        assert_eq!(h.app.updates.state(), State::Available("9.9.9".into()));
    }

    #[test]
    fn tab_and_arrows_reach_the_device() {
        let mut h = Harness::new();
        h.text("a");
        h.key(Key::Tab, Modifiers::NONE);
        h.text("b");
        // Tab moves to column 8, then left twice returns over the b.
        h.key(Key::ArrowLeft, Modifiers::NONE);
        h.key(Key::ArrowLeft, Modifiers::NONE);
        h.text("c");
        h.wait_screen("echo", |s| s.starts_with("a\t") && s.contains("cb"));
    }

    #[test]
    fn dialog_blocks_the_terminal() {
        let mut h = Harness::new();
        h.key(Key::T, SHORTCUT);
        assert!(h.app.dialog.is_some());
        h.frame(vec![]);
        h.text("hidden");
        h.key(Key::Escape, Modifiers::NONE);
        h.frame(vec![]);
        assert!(h.app.dialog.is_none());
        h.frame(vec![]);
        h.text("shown");
        h.wait_screen("echo", |s| s.starts_with("shown"));
    }

    #[test]
    fn collection_dialog_creates_on_enter() {
        let mut h = Harness::new();
        h.app.apply(Action::NewCollection);
        h.frame(vec![]);
        h.frame(vec![]);
        h.text("COM7");
        h.key(Key::Enter, Modifiers::NONE);
        assert!(h.app.dialog.is_some(), "a reserved name must be refused");
        h.text(" bench");
        h.key(Key::Enter, Modifiers::NONE);
        assert!(h.app.dialog.is_none());
        assert!(h.app.groups.iter().any(|g| g.name == "COM7 bench"));
    }

    #[test]
    fn logs_follow_the_session_and_survive_a_restart() {
        let dir = TempDir::new();
        let mut first = app(&dir.0);
        let lab = collection(&mut first, "Lab");
        let id = create(&mut first, lab, "uart");
        let logs = dir.0.join("logs");
        let feed = |app: &mut App, id, text: &str| {
            app.session(id).unwrap().terminal.lock().unwrap().feed(text.as_bytes());
        };
        feed(&mut first, id, "before\n");
        first.session(id).unwrap().log = true;
        first.update_logs();
        feed(&mut first, id, "one\n");
        first.submit_collection(Some(lab), "Bench".into());
        first.update_logs();
        feed(&mut first, id, "two\n");
        drop(first);
        assert_eq!(crate::log::tests::read(&Target::new(&logs, "Lab", "uart")), ["one"]);

        let mut second = app(&dir.0);
        let id = second.groups[0].sessions[0].id;
        feed(&mut second, id, "three\n");
        second.session(id).unwrap().log = false;
        second.update_logs();
        feed(&mut second, id, "after\n");
        assert_eq!(crate::log::tests::read(&Target::new(&logs, "Bench", "uart")), ["two", "three"]);
        assert!(app(&dir.0).settings.log.is_empty());
    }

    #[test]
    fn times_follow_the_session_and_survive_a_restart() {
        let dir = TempDir::new();
        let mut first = app(&dir.0);
        let lab = collection(&mut first, "Lab");
        let id = create(&mut first, lab, "uart");
        first.session(id).unwrap().times = true;
        first.update_logs();
        first.submit_collection(Some(lab), "Bench".into());
        first.update_logs();
        drop(first);

        let mut second = app(&dir.0);
        second.update_logs();
        let id = second.groups[0].sessions[0].id;
        let shown = |app: &mut App| app.session(id).unwrap().terminal.lock().unwrap().show_times;
        assert!(shown(&mut second));
        // SSH sessions never show them.
        second.session(id).unwrap().saved.config = SessionConfig::Ssh(Default::default());
        second.update_logs();
        assert!(!shown(&mut second));
        assert!(second.settings.times.is_empty());
    }

    #[test]
    fn dialogs_do_not_inherit_the_size_of_the_previous_one() {
        type Make = fn(Id) -> Dialog;
        let secret: Make = |session| Dialog::Secret {
            session,
            name: String::new(),
            label: "Password of root@example.com".into(),
            message: "Password needed".into(),
            text: String::new(),
            remember: true,
        };
        let trust: Make = |session| Dialog::Trust {
            session,
            host: "example.com".into(),
            port: 22,
            fingerprint: "SHA256:3kZ0p1mV5n2S8xQeT7rB4uYcW9dHfJgLaKoNiMvXs6E".into(),
            key: String::new(),
        };
        let rect = |dialogs: &[Make]| {
            let mut h = Harness::new();
            for make in dialogs {
                h.app.dialog = Some(make(h.id));
                for _ in 0..5 {
                    h.frame(vec![]);
                }
            }
            h.app.ctx.memory(|m| m.area_rect(dialogs::id())).unwrap()
        };
        let form: Make = |id| Dialog::Session(SessionForm::new(id));
        for (name, dialog) in [("secret", secret), ("trust", trust)] {
            let (alone, after) = (rect(&[dialog]), rect(&[form, trust, dialog]));
            println!("{name}: alone {alone:?}, after others {after:?}");
            assert_eq!(alone, after, "{name}");
            assert!((alone.center() - egui::pos2(500.0, 300.0)).length() < 2.0, "{name} is not centered: {alone:?}");
        }
    }

    #[test]
    fn ssh_asks_for_trust_and_password() {
        use crate::ssh::{SshConfig, tests as server};
        let port = server::serve(&server::new_key(), &server::new_key(), &[russh::MethodKind::Password]);
        let dir = TempDir::new();
        let mut h = Harness::new();
        h.app.local = Arc::new(Local::isolated(&dir.0));
        let drafts = h.app.drafts();
        let config = SshConfig { host: "127.0.0.1".into(), port, user: "pig".into(), ..Default::default() };
        let mut form = SessionForm::new(drafts);
        form.fill(SavedSession { name: "ssh".into(), config: SessionConfig::Ssh(config) });
        h.app.submit_session(form);
        h.id = h.app.current().unwrap();

        let ask = |h: &mut Harness, what: &str, right: fn(&Dialog) -> bool| {
            wait(what, || {
                h.frame(vec![]);
                h.app.dialog.as_ref().is_some_and(right)
            });
            h.frame(vec![]);
        };
        ask(&mut h, "trust", |d| matches!(d, Dialog::Trust { .. }));
        h.key(Key::Enter, Modifiers::NONE);
        ask(&mut h, "password", |d| matches!(d, Dialog::Secret { .. }));
        h.text("wrong");
        h.key(Key::Enter, Modifiers::NONE);
        ask(&mut h, "again", |d| matches!(d, Dialog::Secret { message, .. } if message.contains("refused")));
        h.text("secret");
        h.key(Key::Enter, Modifiers::NONE);
        h.wait_screen("shell", |s| s.contains("welcome"));

        // Leaving the shell stops the session instead of opening it again.
        h.frame(vec![]);
        h.frame(vec![]);
        h.key(Key::D, Modifiers::CTRL);
        let id = h.id;
        wait("end", || matches!(h.app.session(id).unwrap().status(), Status::Stopped(_)));
        h.frame(vec![]);
        assert!(h.app.dialog.is_none());
    }

    #[test]
    fn lines_can_be_sent_over_serial() {
        let mut h = Harness::new();
        let id = h.id;
        h.app.ctx.memory_mut(|m| m.request_focus(send_field_id(id)));
        h.frame(vec![]);
        h.text("one");
        h.key(Key::Enter, Modifiers::NONE);
        h.app.set_line_ending(id, LineEnding::CrLf);
        h.text("two");
        h.key(Key::Enter, Modifiers::NONE);
        // The echo of CR returns to the first column, so the second line covers the first.
        h.wait_screen("echo", |s| s.starts_with("two\n"));
        assert_eq!(h.app.session(id).unwrap().input.sent, ["one", "two"]);
    }

    #[test]
    fn lines_can_be_sent_over_rtt() {
        use crate::rtt::{Link, RttConfig};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = listener.local_addr().unwrap().to_string();
        let mut h = Harness::new();
        let drafts = h.app.drafts();
        let config = RttConfig { link: Link::Tcp, server, ..Default::default() };
        let id = h.app.add_session(drafts, SavedSession { name: "rtt".into(), config: SessionConfig::Rtt(config) });
        let ctx = h.app.ctx.clone();
        h.app.open(id);
        h.app.session(id).unwrap().connect(&ctx);
        let (mut target, _) = listener.accept().unwrap();
        wait("connect", || h.app.session(id).unwrap().status() == Status::Connected);
        h.frame(vec![]);
        h.frame(vec![]);
        ctx.memory_mut(|m| m.request_focus(send_field_id(id)));
        h.frame(vec![]);

        h.text("help è");
        h.key(Key::Enter, Modifiers::NONE);
        h.app.set_line_ending(id, LineEnding::CrLf);
        h.frame(vec![]);
        // The field keeps the keyboard, and the arrow brings the line back.
        h.key(Key::ArrowUp, Modifiers::NONE);
        h.text("!");
        h.key(Key::Enter, Modifiers::NONE);
        let expected = "help è\nhelp è!\r\n";
        let mut received = vec![0; expected.len()];
        target.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        target.read_exact(&mut received).unwrap();
        assert_eq!(String::from_utf8(received).unwrap(), expected);
    }

    #[test]
    fn output_can_be_searched_with_the_keyboard() {
        let mut h = Harness::new();
        h.text("one two one");
        h.wait_screen("echo", |s| s.starts_with("one two one"));
        h.key(Key::F, SHORTCUT);
        h.frame(vec![]);
        h.frame(vec![]);
        h.text("one");
        let selected = |h: &mut Harness| {
            let id = h.id;
            let terminal = h.app.session(id).unwrap().terminal.lock().unwrap();
            let range = terminal.term().selection.as_ref()?.to_range(terminal.term())?;
            Some((range.start.column.0, range.end.column.0))
        };
        assert_eq!(selected(&mut h), Some((8, 10)));
        h.key(Key::Enter, Modifiers::NONE);
        assert_eq!(selected(&mut h), Some((0, 2)));
        h.key(Key::Enter, Modifiers::SHIFT);
        assert_eq!(selected(&mut h), Some((8, 10)));
        // The field had the keyboard all along. Closing gives it back, and keeps the match selected.
        h.key(Key::Escape, Modifiers::NONE);
        assert_eq!(selected(&mut h), Some((8, 10)));
        h.frame(vec![]);
        h.frame(vec![]);
        h.text("!");
        h.wait_screen("echo", |s| s.starts_with("one two one!"));
    }

    #[test]
    fn a_line_of_the_list_opens_its_context() {
        let mut h = Harness::new();
        let id = h.id;
        for i in 0..200 {
            let line = if i % 50 == 20 { format!("[E] number {i}\n") } else { format!("[I] number {i}\n") };
            h.app.session(id).unwrap().terminal.lock().unwrap().feed(line.as_bytes());
        }
        h.key(Key::F, Modifiers::COMMAND);
        h.frame(vec![]);
        h.app.session(id).unwrap().terminal.lock().unwrap().search.set("[E]", false);
        for _ in 0..4 {
            h.frame(vec![]);
        }
        // The list has four lines, below the terminal.
        let chosen = |h: &mut Harness| {
            let session = h.app.session(id).unwrap();
            let terminal = session.terminal.lock().unwrap();
            terminal.search.context_for_test(terminal.term(), terminal.dropped())
        };
        let mut seen = Vec::new();
        for y in (300..520).step_by(8) {
            h.click(egui::pos2(330.0, y as f32));
            seen.extend(chosen(&mut h));
        }
        seen.dedup();
        assert_eq!(seen.len(), 4, "{seen:?}");
        let expected: Vec<_> = (15..=25).map(|i| format!("[{}] number {i}", if i == 20 { 'E' } else { 'I' })).collect();
        assert_eq!(seen[0], expected);
    }

    #[test]
    fn modbus_tables_work_with_the_mouse() {
        let mut h = Harness::new();
        let drafts = h.app.drafts();
        let config = ModbusConfig { server: modbus::demo::serve(), every_ms: 10, ..Default::default() };
        let mut form = SessionForm::new(drafts);
        form.fill(SavedSession { name: "plc".into(), config: SessionConfig::Modbus(config) });
        h.app.submit_session(form);
        let id = h.app.current().unwrap();
        let read = |h: &mut Harness, what: &str, right: &dyn Fn(&[u16]) -> bool| {
            wait(what, || {
                h.frame(vec![]);
                h.app.session(id).unwrap().modbus.values().is_some_and(|v| right(&v))
            });
        };
        read(&mut h, "values", &|v| v[2] == 0);
        // The value at address 2: a click selects it, so typing replaces it.
        h.click(egui::pos2(396.0, 265.0));
        h.text("55");
        h.key(Key::Enter, Modifiers::NONE);
        read(&mut h, "write", &|v| v[..4] == [230, 1500, 55, 65535]);

        let count = egui::pos2(616.0, 104.0);
        for (typed, expected) in [("3", 3), ("126", 3)] {
            h.click(count);
            h.key(Key::A, Modifiers::COMMAND);
            h.text(typed);
            h.key(Key::Enter, Modifiers::NONE);
            h.frame(vec![]);
            let SessionConfig::Modbus(config) = &h.app.session(id).unwrap().saved.config else { panic!() };
            assert_eq!(config.block.count, expected, "after typing {typed}");
        }
        read(&mut h, "shorter block", &|v| v.len() == 3);
        assert_eq!(h.app.session(id).unwrap().status(), Status::Connected);
    }

    #[test]
    fn modbus_values_can_be_read_and_written() {
        let mut h = Harness::new();
        let drafts = h.app.drafts();
        let config = ModbusConfig { server: modbus::demo::serve(), every_ms: 10, ..Default::default() };
        let mut form = SessionForm::new(drafts);
        form.fill(SavedSession { name: "plc".into(), config: SessionConfig::Modbus(config.clone()) });
        h.app.submit_session(form);
        let id = h.app.current().unwrap();
        let read = |h: &mut Harness, what: &str, right: &dyn Fn(&[u16]) -> bool| {
            wait(what, || {
                h.frame(vec![]);
                h.app.session(id).unwrap().modbus.values().is_some_and(|v| right(&v))
            });
        };
        read(&mut h, "values", &|v| v.len() == 10 && v[..4] == [230, 1500, 0, 65535]);

        let write = |h: &mut Harness, text: &str| {
            h.app.session(id).unwrap().modbus.edit(2);
            h.frame(vec![]);
            h.frame(vec![]);
            h.text(text);
        };
        write(&mut h, "77");
        h.key(Key::Escape, Modifiers::NONE);
        write(&mut h, "100");
        h.key(Key::Enter, Modifiers::NONE);
        read(&mut h, "write", &|v| {
            assert_ne!(v[2], 77, "Escape must not write");
            v[2] == 100
        });

        // Another block is read over the same connection.
        let block = modbus::Block { registers: modbus::Registers::Coils, count: 3, ..config.block };
        let config = ModbusConfig { block, ..config };
        assert!(h.app.set_config(id, SessionConfig::Modbus(config.clone())));
        h.app.session(id).unwrap().modbus.apply(&config);
        read(&mut h, "coils", &|v| v == [0, 1, 0]);
        write(&mut h, "1");
        h.key(Key::Enter, Modifiers::NONE);
        read(&mut h, "coil", &|v| v == [0, 1, 1]);
        let traffic = h.app.session(id).unwrap().terminal.lock().unwrap().text();
        assert_eq!(traffic.matches("Connected").count(), 0);
        assert!(traffic.contains("> 0") && traffic.contains("< 0"), "{traffic}");
    }

    #[test]
    fn targets_can_be_searched_with_the_keyboard() {
        let mut h = Harness::new();
        let drafts = h.app.drafts();
        let mut form = SessionForm::new(drafts);
        let config = crate::rtt::RttConfig { link: crate::rtt::Link::Probe, ..Default::default() };
        form.fill(SavedSession { name: "board".into(), config: SessionConfig::Rtt(config) });
        h.app.dialog = Some(Dialog::Session(form));
        wait("the targets", || crate::rtt::targets(crate::rtt::Link::Probe, || ()).is_some());
        egui::Popup::open_id(&h.app.ctx, crate::dialogs::target_list_id());
        h.frame(vec![]);
        h.frame(vec![]);
        h.text("xxaa nrf52840");
        h.frame(vec![]);
        h.key(Key::Enter, Modifiers::NONE);
        h.frame(vec![]);
        assert!(!egui::Popup::is_any_open(&h.app.ctx));
        let Some(Dialog::Session(form)) = &h.app.dialog else { panic!("Enter must only close the list") };
        let SessionConfig::Rtt(config) = form.session().config else { panic!() };
        assert_eq!(config.target, "nRF52840_xxAA");

        // Rows far down the list can be reached too.
        egui::Popup::open_id(&h.app.ctx, crate::dialogs::target_list_id());
        h.frame(vec![]);
        h.key(Key::A, Modifiers::COMMAND);
        h.text("nrf52840");
        h.frame(vec![]);
        h.frame(vec![]);
        h.key(Key::A, Modifiers::COMMAND);
        h.text("stm32");
        h.frame(vec![]);
        h.frame(vec![]);
        let popup = h.app.ctx.memory(|m| m.area_rect(crate::dialogs::target_list_id())).unwrap();
        assert!(popup.height() > 260.0, "the list must grow again: {popup:?}");
        for _ in 0..300 {
            h.key(Key::ArrowDown, Modifiers::NONE);
        }
        h.key(Key::Enter, Modifiers::NONE);
        h.frame(vec![]);
        let Some(Dialog::Session(form)) = &h.app.dialog else { panic!() };
        let SessionConfig::Rtt(config) = form.session().config else { panic!() };
        let targets = crate::rtt::targets(crate::rtt::Link::Probe, || ()).unwrap();
        assert_eq!(config.target, crate::rtt::matching(targets, "stm32")[300]);
    }

    #[test]
    fn a_target_of_another_connection_leads_to_the_similar_ones() {
        use crate::rtt::{Link, RttConfig, targets};
        let mut h = Harness::new();
        let mut form = SessionForm::new(h.app.drafts());
        // The name that J-Link has for nRF54L15.
        let config = RttConfig { link: Link::Probe, target: "nRF54L15_M33".into(), ..Default::default() };
        form.fill(SavedSession { name: "board".into(), config: SessionConfig::Rtt(config) });
        h.app.dialog = Some(Dialog::Session(form));
        wait("the targets", || targets(Link::Probe, || ()).is_some());
        h.frame(vec![]);
        h.frame(vec![]);
        h.click(egui::pos2(385.0, 298.0));
        assert!(egui::Popup::is_id_open(&h.app.ctx, crate::dialogs::target_list_id()));
        h.key(Key::Enter, Modifiers::NONE);
        h.frame(vec![]);
        let Some(Dialog::Session(form)) = &h.app.dialog else { panic!() };
        let SessionConfig::Rtt(config) = form.session().config else { panic!() };
        assert_eq!(config.target, "nRF54L15");
    }

    #[test]
    fn any_baud_rate_can_be_typed() {
        let mut h = Harness::new();
        let mut form = SessionForm::new(h.app.drafts());
        form.fill(saved("uart"));
        h.app.dialog = Some(Dialog::Session(form));
        h.frame(vec![]);
        h.frame(vec![]);
        let baud_rate = |h: &Harness| {
            let Some(Dialog::Session(form)) = &h.app.dialog else { panic!() };
            let SessionConfig::Serial(config) = form.session().config else { panic!() };
            config.baud_rate
        };
        assert_eq!(baud_rate(&h), 115200);
        h.click(egui::pos2(329.0, 296.0));
        h.key(Key::A, Modifiers::COMMAND);
        h.key(Key::Backspace, Modifiers::NONE);
        assert_eq!(baud_rate(&h), 0);
        for key in ["7", "4", "x", "8", "8", "0"] {
            h.text(key);
        }
        assert_eq!(baud_rate(&h), 74880);
        h.key(Key::Backspace, Modifiers::NONE);
        assert_eq!(baud_rate(&h), 7488);
    }

    #[test]
    fn switch_and_drag_work_with_the_mouse() {
        let mut h = Harness::new();
        h.click(LAB_SWITCH);
        assert!(h.app.groups[0].active);
        // The session is the last row of the sidebar.
        let row = (100..300).step_by(4).map(|y| egui::pos2(100.0, y as f32)).find(|pos| {
            h.app.layout.close(h.id);
            h.click(*pos);
            h.app.current().is_some()
        });
        h.drag(row.expect("the session row can be clicked"), LAB);
        assert_eq!(h.app.groups[0].sessions.len(), 1);
        assert_eq!(h.app.session(h.id).unwrap().status(), Status::Connected);
    }

    #[test]
    fn a_connected_session_keeps_its_tab() {
        let dir = TempDir::new();
        let mut app = app(&dir.0);
        let lab = collection(&mut app, "Lab");
        let [a, b, c] = ["a", "b", "c"].map(|name| app.add_session(lab, saved(name)));
        app.apply(Action::Peek(a));
        app.connect(a);
        app.apply(Action::Peek(b));
        app.apply(Action::Peek(c));
        assert_eq!(tabs(&app), [a, c]);
        app.apply(Action::Keep(c));
        app.apply(Action::Peek(b));
        assert_eq!(tabs(&app), [a, c, b]);
    }

    #[test]
    fn dropped_sessions_split_the_space() {
        let mut h = Harness::new();
        let drafts = h.app.drafts();
        let first = h.id;
        let second = h.app.add_session(drafts, saved("other"));
        h.frame(vec![]);
        // The new one is the last row of the sidebar.
        let row = (100..400).rev().step_by(4).map(|y| egui::pos2(100.0, y as f32)).find(|pos| {
            h.click(*pos);
            h.app.current() == Some(second)
        });
        let row = row.unwrap();
        let all = |h: &Harness| h.app.layout.sections().iter().map(|s| s.tabs.clone()).collect::<Vec<_>>();
        h.app.close(second);
        h.drag(row, egui::pos2(950.0, 300.0));
        assert_eq!((all(&h), h.app.current()), (vec![vec![first], vec![second]], Some(second)));
        h.frame(vec![]);
        // The section that is clicked gets the keyboard.
        h.click(egui::pos2(400.0, 300.0));
        assert_eq!(h.app.current(), Some(first));
        h.text("typed");
        h.wait_screen("echo", |s| s.contains("typed"));
        // The bar between the two moves.
        let width = |h: &mut Harness| h.app.session(first).unwrap().terminal.lock().unwrap().size().0;
        let before = width(&mut h);
        h.drag(egui::pos2(635.0, 300.0), egui::pos2(750.0, 300.0));
        assert!(width(&mut h) > before + 10);
        // A tab dropped in the middle of another section joins its tabs, and its own section goes away.
        h.drag(egui::pos2(810.0, 25.0), egui::pos2(500.0, 300.0));
        assert_eq!(all(&h), [[first, second]]);
        h.frame(vec![]);
        // And from the tabs it can go below.
        h.drag(egui::pos2(310.0, 25.0), egui::pos2(600.0, 480.0));
        assert_eq!((all(&h), h.app.current()), (vec![vec![second], vec![first]], Some(first)));
        h.app.session(first).unwrap().hex = true;
        h.frame(vec![]);
        h.frame(vec![]);
    }

    #[test]
    fn the_text_size_follows_the_keys_and_survives_a_restart() {
        let dir = TempDir::new();
        let mut h = Harness::new();
        h.app.root = Some(dir.0.clone());
        let columns = |h: &mut Harness| h.app.session(h.id).unwrap().terminal.lock().unwrap().size().0;
        h.frame(vec![]);
        let before = columns(&mut h);
        for _ in 0..4 {
            h.key(Key::Plus, Modifiers::COMMAND);
        }
        h.frame(vec![]);
        assert!(columns(&mut h) < before);
        assert_eq!(app(&dir.0).settings.text_size, Some(18.0));
        h.key(Key::Num0, Modifiers::COMMAND);
        h.frame(vec![]);
        h.frame(vec![]);
        assert_eq!(columns(&mut h), before);
        assert_eq!(app(&dir.0).settings.text_size, None);
    }

    #[test]
    fn a_duplicate_is_a_new_session_to_change() {
        let dir = TempDir::new();
        let mut app = app(&dir.0);
        let lab = collection(&mut app, "Lab");
        let id = create(&mut app, lab, "uart");
        app.apply(Action::Duplicate(id));
        let Some(Dialog::Session(form)) = &app.dialog else { panic!() };
        assert_eq!((form.edit, form.group), (None, lab));
        let copy = form.session();
        assert_eq!(copy.name, "uart copy");
        assert_eq!(copy.config, app.session(id).unwrap().saved.config);
    }
}
