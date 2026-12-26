//! J-Link probes, through the DLL of the SEGGER software installed on this PC.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{self, ErrorKind, Read, Write};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock, TryLockError};
use std::time::{Duration, Instant};

use libloading::Library;

use super::{IDLE, Interface, ProbeInfo, RttConfig, SEARCH_TIME, Search, parse_number, parse_ranges};
use crate::connection::Port;

const USB: c_int = 1;
const RTT_START: u32 = 0;
const RTT_STOP: u32 = 1;
const RTT_BUFFER_COUNT: u32 = 3;
const UP: u32 = 0;
const DOWN: u32 = 1;

type Log = extern "C" fn(*const c_char);

/// Loads the functions used here, all from one library.
macro_rules! dll {
    ($($field:ident = $symbol:literal: fn($($arg:ty),*) -> $ret:ty;)*) => {
        struct Dll {
            $($field: unsafe extern "C" fn($($arg),*) -> $ret,)*
            _library: Library,
        }

        impl Dll {
            fn load(path: &std::path::Path) -> Result<Self, libloading::Error> {
                // SAFETY: the signatures match the SEGGER API, and the library is never unloaded
                // while they are in use because it is stored beside them.
                unsafe {
                    let library = Library::new(path)?;
                    Ok(Self { $($field: *library.get(concat!($symbol, "\0").as_bytes())?,)* _library: library })
                }
            }
        }
    };
}

dll! {
    open_ex = "JLINKARM_OpenEx": fn(Option<Log>, Option<Log>) -> *const c_char;
    close = "JLINKARM_Close": fn() -> ();
    list = "JLINKARM_EMU_GetList": fn(c_int, *mut Emulator, c_int) -> c_int;
    select = "JLINKARM_EMU_SelectByUSBSN": fn(u32) -> c_int;
    probe_connected = "JLINKARM_EMU_IsConnected": fn() -> c_char;
    exec = "JLINKARM_ExecCommand": fn(*const c_char, *mut c_char, c_int) -> c_int;
    interface = "JLINKARM_TIF_Select": fn(c_int) -> c_int;
    speed = "JLINKARM_SetSpeed": fn(u32) -> ();
    connect = "JLINKARM_Connect": fn() -> c_int;
    device_index = "JLINKARM_DEVICE_GetIndex": fn(*const c_char) -> c_int;
    device_info = "JLINKARM_DEVICE_GetInfo": fn(c_int, *mut Device) -> c_int;
    rtt_control = "JLINK_RTTERMINAL_Control": fn(u32, *mut c_void) -> c_int;
    rtt_read = "JLINK_RTTERMINAL_Read": fn(u32, *mut u8, u32) -> c_int;
    rtt_write = "JLINK_RTTERMINAL_Write": fn(u32, *const u8, u32) -> c_int;
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Emulator {
    serial: u32,
    connection: u32,
    usb_address: u32,
    ip_address: [u8; 16],
    time: i32,
    time_us: u64,
    hardware_version: u32,
    mac_address: [u8; 6],
    product: [c_char; 32],
    nickname: [c_char; 32],
    firmware: [c_char; 112],
    dhcp: [c_char; 4],
    padding: [c_char; 34],
}

#[repr(C)]
struct Device {
    size: u32,
    name: *const c_char,
    core_id: u32,
    flash_address: u32,
    ram_address: u32,
    endian: c_char,
    flash_size: u32,
    ram_size: u32,
    manufacturer: *const c_char,
    flash_areas: [[u32; 2]; 32],
    ram_areas: [[u32; 2]; 32],
    core: u32,
}

#[repr(C)]
struct RttStart {
    control_block: u32,
    reserved: [u32; 3],
}

/// The installed DLL. A missing one is looked for again, in case it gets installed.
fn dll() -> Result<&'static Dll, String> {
    static DLL: OnceLock<Dll> = OnceLock::new();
    if let Some(dll) = DLL.get() {
        return Ok(dll);
    }
    let path = find().ok_or("J-Link software not found. Install it from segger.com")?;
    let loaded = Dll::load(&path).map_err(|e| format!("Cannot load {}: {e}", path.display()))?;
    Ok(DLL.get_or_init(|| loaded))
}

fn find() -> Option<PathBuf> {
    const FILE: &str = "JLink_x64.dll";
    let registered = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(r"Software\SEGGER\J-Link")
        .and_then(|key| key.get_value::<String, _>("InstallPath"))
        .map(|dir| PathBuf::from(dir).join(FILE));
    if let Some(path) = registered.ok().filter(|p| p.is_file()) {
        return Some(path);
    }
    let root = PathBuf::from(std::env::var_os("ProgramFiles")?).join("SEGGER");
    let dirs = std::fs::read_dir(root).ok()?.filter_map(|e| Some(e.ok()?.path().join(FILE)));
    // The folder names end with the version.
    dirs.filter(|p| p.is_file()).max()
}

pub fn probes() -> Vec<ProbeInfo> {
    let Ok(dll) = dll() else { return Vec::new() };
    const MAX: usize = 16;
    // SAFETY: plain data, valid when zeroed, and the DLL writes at most MAX entries.
    let (found, list) = unsafe {
        let mut list = [std::mem::zeroed::<Emulator>(); MAX];
        ((dll.list)(USB, list.as_mut_ptr(), MAX as c_int), list)
    };
    let name = |e: &Emulator| {
        let bytes: Vec<u8> = e.product.iter().map(|c| *c as u8).take_while(|c| *c != 0).collect();
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let count = usize::try_from(found).unwrap_or(0).min(MAX);
    list[..count].iter().map(|e| ProbeInfo { serial: e.serial.to_string(), name: name(e) }).collect()
}

pub fn targets() -> Vec<String> {
    let Ok(dll) = dll() else { return Vec::new() };
    // SAFETY: index -1 returns the count. Otherwise the DLL fills the struct, whose size it checks,
    // and the name points to static data.
    unsafe {
        let count = (dll.device_info)(-1, std::ptr::null_mut());
        let mut names: Vec<_> = (0..count)
            .filter_map(|i| {
                let mut device = std::mem::zeroed::<Device>();
                device.size = size_of::<Device>() as u32;
                (dll.device_info)(i, &mut device);
                (!device.name.is_null()).then(|| CStr::from_ptr(device.name).to_string_lossy().into_owned())
            })
            .collect();
        names.sort();
        names.dedup();
        names
    }
}

/// The DLL handles one connection per process.
static IN_USE: Mutex<()> = Mutex::new(());
/// The last error the DLL reported. Collecting them also keeps it from opening message boxes.
static LAST_ERROR: Mutex<String> = Mutex::new(String::new());

extern "C" fn on_log(_: *const c_char) {}

extern "C" fn on_error(text: *const c_char) {
    if !text.is_null() {
        // SAFETY: the DLL passes a valid string for the duration of the call.
        let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
        if let Some(line) = text.lines().map(str::trim).find(|l| !l.is_empty()) {
            *LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()) = line.to_owned();
        }
    }
}

fn last_error(fallback: &str) -> String {
    let error = std::mem::take(&mut *LAST_ERROR.lock().unwrap_or_else(|e| e.into_inner()));
    if error.is_empty() { fallback.to_owned() } else { error }
}

struct JLinkPort {
    dll: &'static Dll,
    channel: u32,
    has_input: bool,
    checked: Instant,
    _in_use: MutexGuard<'static, ()>,
}

pub fn open(config: &RttConfig) -> Result<Box<dyn Port>, String> {
    let dll = dll()?;
    let in_use = match IN_USE.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => return Err("J-Link is in use by another session".into()),
    };
    last_error("");

    let wanted = config.probe.trim();
    let serial = match wanted {
        "" => None,
        _ => Some(wanted.parse::<u32>().map_err(|_| format!("{wanted} is not a J-Link serial number"))?),
    };
    // Checked first, because opening without a probe can show a window.
    let probes = probes();
    match serial {
        None if probes.is_empty() => return Err("No J-Link found".into()),
        Some(_) if !probes.iter().any(|p| p.serial == wanted) => return Err(format!("J-Link {wanted} not found")),
        _ => {}
    }
    let target = config.target.trim();
    let name = CString::new(target).map_err(|_| "The target name is not valid")?;
    // SAFETY: valid C string. An unknown target would show a window when connecting.
    if unsafe { (dll.device_index)(name.as_ptr()) } < 0 {
        return Err(format!("The J-Link software does not know the target {target}"));
    }

    // From here on, dropping the port closes the probe.
    let mut port =
        JLinkPort { dll, channel: config.channel, has_input: false, checked: Instant::now(), _in_use: in_use };
    // SAFETY: calls follow the order the SEGGER manual asks for, with valid pointers.
    unsafe {
        if let Some(serial) = serial {
            if (dll.select)(serial) < 0 {
                return Err(format!("J-Link {wanted} not found"));
            }
        }
        // Updating the probe is up to the user.
        let _ = port.exec("DisableAutoUpdateFW");
        let error = (dll.open_ex)(Some(on_log), Some(on_error));
        if !error.is_null() {
            return Err(CStr::from_ptr(error).to_string_lossy().lines().next().unwrap_or_default().to_owned());
        }
        port.exec(&format!("device = {target}"))?;
        (dll.interface)(match config.interface {
            Interface::Jtag => 0,
            Interface::Swd => 1,
        });
        (dll.speed)(config.speed_khz);
        if (dll.connect)() < 0 {
            return Err(format!("Cannot connect to {target}: {}", last_error("no answer from the target")));
        }
    }

    let mut start = RttStart { control_block: 0, reserved: [0; 3] };
    match config.search {
        Search::Automatic => {}
        Search::Ranges => {
            let ranges = parse_ranges(&config.ranges)?;
            let ranges: Vec<_> = ranges.iter().map(|r| format!("{:#x} {:#x}", r.start, r.size)).collect();
            port.exec(&format!("SetRTTSearchRanges {}", ranges.join(", ")))?;
        }
        Search::Exact => start.control_block = parse_number(&config.address)?,
    }
    // SAFETY: the struct outlives the call.
    if unsafe { (dll.rtt_control)(RTT_START, (&raw mut start).cast()) } < 0 {
        return Err(last_error("Cannot start RTT"));
    }
    let began = Instant::now();
    let channels = loop {
        // Negative until the control block is found.
        match port.buffer_count(UP) {
            n if n > 0 => break n as u32,
            _ if began.elapsed() > SEARCH_TIME => return Err("RTT control block not found".into()),
            _ => std::thread::sleep(IDLE * 4),
        }
    };
    if config.channel >= channels {
        return Err(format!("The firmware has no RTT channel {}", config.channel));
    }
    port.has_input = i64::from(port.buffer_count(DOWN)) > i64::from(config.channel);
    Ok(Box::new(port))
}

impl JLinkPort {
    fn exec(&self, command: &str) -> Result<(), String> {
        let command = CString::new(command).map_err(|e| e.to_string())?;
        let mut error = [0 as c_char; 256];
        // SAFETY: the buffer size is passed along, and the last byte stays zero.
        unsafe {
            (self.dll.exec)(command.as_ptr(), error.as_mut_ptr(), error.len() as c_int - 1);
            match CStr::from_ptr(error.as_ptr()).to_string_lossy().trim() {
                "" => Ok(()),
                text => Err(text.to_owned()),
            }
        }
    }

    fn buffer_count(&self, mut direction: u32) -> c_int {
        // SAFETY: the DLL reads the direction during the call.
        unsafe { (self.dll.rtt_control)(RTT_BUFFER_COUNT, (&raw mut direction).cast()) }
    }
}

impl Port for JLinkPort {
    fn accepts_input(&self) -> bool {
        self.has_input
    }
}

impl Read for JLinkPort {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        // SAFETY: the DLL writes at most the given size.
        let n = unsafe { (self.dll.rtt_read)(self.channel, buffer.as_mut_ptr(), buffer.len() as u32) };
        if n > 0 {
            return Ok(n as usize);
        }
        if n < 0 {
            return Err(io::Error::other(last_error("Connection to the target lost")));
        }
        // An unplugged probe reads as an idle target.
        if self.checked.elapsed() > Duration::from_secs(1) {
            self.checked = Instant::now();
            // SAFETY: no arguments.
            if unsafe { (self.dll.probe_connected)() } == 0 {
                return Err(io::Error::other("J-Link disconnected"));
            }
        }
        std::thread::sleep(IDLE);
        Err(ErrorKind::TimedOut.into())
    }
}

impl Write for JLinkPort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if !self.has_input {
            // The firmware does not read input, so there is nowhere to send it.
            return Ok(bytes.len());
        }
        // SAFETY: the DLL reads at most the given size.
        let n = unsafe { (self.dll.rtt_write)(self.channel, bytes.as_ptr(), bytes.len() as u32) };
        usize::try_from(n).map_err(|_| io::Error::other(last_error("Connection to the target lost")))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Drop for JLinkPort {
    fn drop(&mut self) {
        // SAFETY: closing is allowed at any point after loading.
        unsafe {
            (self.dll.rtt_control)(RTT_STOP, std::ptr::null_mut());
            (self.dll.close)();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs the SEGGER software, but no probe. It never opens one.
    #[test]
    fn installed_dll_answers() {
        if find().is_none() {
            return eprintln!("skipped: no J-Link software");
        }
        let targets = targets();
        println!("{} targets, probes: {:?}", targets.len(), probes());
        assert!(targets.iter().any(|t| t == "nRF52840_xxAA"));
        assert!(targets.iter().any(|t| t == "STM32F407VG"));
    }
}
