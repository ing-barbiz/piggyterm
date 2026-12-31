<div align="center">
  <img src="assets/icon.png" width="128" alt="piggyterm logo">

# piggyterm

A sleek dark terminal for SSH, serial, RTT, Modbus and local shell sessions on Windows, macOS and Linux.

  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-3DA639?style=flat-square"></a>
  <a href="https://www.rust-lang.org"><img alt="Made with Rust" src="https://img.shields.io/badge/made_with-Rust-CE422B?style=flat-square&logo=rust&logoColor=white"></a>
  <a href="https://github.com/emilk/egui"><img alt="Interface: egui" src="https://img.shields.io/badge/interface-egui-8250DF?style=flat-square"></a>
  <a href="#build"><img alt="Platform: Windows, macOS, Linux" src="https://img.shields.io/badge/platform-Windows_%7C_macOS_%7C_Linux-0078D4?style=flat-square"></a>
  <a href="#collections"><img alt="Sessions: SSH, serial, RTT, Modbus" src="https://img.shields.io/badge/sessions-SSH_%7C_serial_%7C_RTT_%7C_Modbus-0E8A8A?style=flat-square"></a>

  <img src="assets/screenshot-sections.png" width="800" alt="piggyterm with a terminal and a Modbus device side by side">

  <img src="assets/screenshot.png" width="800" alt="piggyterm connected to a target over RTT">

  <img src="assets/screenshot-modbus.png" width="800" alt="piggyterm reading the registers of a Modbus device">

</div>

## Download

Get the file for your system from the [latest release](https://github.com/ing-barbiz/piggyterm/releases/latest), and extract it. There is nothing to install.

- **Windows** (64-bit): run `piggyterm.exe`. The program is not signed, so Windows may show a warning the first time: choose **More info > Run anyway**.
- **macOS** (Apple Silicon): move `piggyterm.app` to Applications and open it. macOS refuses it the first time, because it is not signed by a registered developer: go to **System Settings > Privacy & Security** and choose **Open Anyway**.
- **Linux** (64-bit x86, from the times of Ubuntu 22.04 and Debian 12 or later): run `./piggyterm`. Serial ports and probes need the steps below.

This page gives the folders and shortcuts of Windows. On macOS, `%APPDATA%\piggyterm` is `~/Library/Application Support/piggyterm`, passwords are kept in the Keychain, and serial ports have names such as `/dev/cu.usbserial-1`. On Linux, the folder is `~/.config/piggyterm`, the shortcuts are the same as on Windows, and passwords are kept in the keyring of the desktop, such as GNOME Keyring or KWallet.

### Access to the hardware on Linux

Linux does not let every user reach the hardware:

- **Serial ports:** add yourself to their group with `sudo usermod -aG dialout $USER`, then log in again. On Arch the group is `uucp`.
- **ST-Link and CMSIS-DAP probes:** copy `69-piggyterm.rules` to `/etc/udev/rules.d`, as the file explains. J-Link needs only the SEGGER software.

## Build

On Windows, the project builds with the GNU toolchain, which needs no Visual Studio:

```powershell
rustup toolchain install stable-x86_64-pc-windows-gnu
rustup override set stable-x86_64-pc-windows-gnu
cargo run --release
```

On macOS, `cargo run --release` is enough, and `sh tools/macos-app.sh` makes the app. On Linux it is the same, with a C compiler installed, and `sh tools/linux-tar.sh` makes the package.

`cargo run -- --demo` opens sample sessions, to work on the interface without a device.

## Collections

A collection is a group of sessions. New sessions go to **Drafts** unless you pick a collection; drag them to move them.

The switch of a collection connects all its sessions when it goes on **Auto**, and disconnects them all when it goes off. On Auto they also connect when piggyterm starts, and stay connected in the background when you close their tab.

Some sessions cannot be connected together: those on the same serial port, those on the same probe, and all those over J-Link. For these:

- **Connect** always wins: it disconnects the session that has the port.
- **Disconnect** leaves the port free, also for other programs, until you connect a session again.
- Auto never takes a port from another session. When several want the same one, the first in the list gets it.

Each collection is one TOML file in `%APPDATA%\piggyterm\collections`. **Show folder** opens it. Right click it and choose **Change folder** to keep them elsewhere, such as in a Git repository. Changes made outside the app are picked up when its window gets the focus.

```toml
[[session]]
type = "serial"
name = "sensor-uart"
port = "COM7"
# Optional, with these defaults:
baud_rate = 115200      # any speed that the adapter accepts
data_bits = 8
parity = "none"         # none, even, odd
stop_bits = 1
flow_control = "none"   # none, rts_cts, xon_xoff
lf_is_newline = true
line_ending = "cr"      # added by the send field: lf, cr, cr_lf, none
```

SSH sessions look like this:

```toml
[[session]]
type = "ssh"
name = "gateway"
host = "gateway.example.com"
user = "root"
# Optional, with these defaults:
port = 22
login = "password"      # password, key, agent
# key_file = "~/.ssh/lab"   with login = "key"; without it, the usual keys in ~/.ssh
```

RTT sessions look like this:

```toml
[[session]]
type = "rtt"
name = "nrf52-dk"
connection = "j_link"   # j_link, probe (ST-Link, CMSIS-DAP), tcp
target = "nRF52840_xxAA"
# Optional, with these defaults:
interface = "swd"       # swd, jtag
speed_khz = 4000
channel = 0
search = "automatic"    # automatic, ranges, exact
lf_is_newline = true
line_ending = "lf"      # added by the send field: lf, cr, cr_lf, none
# search_ranges = "0x20000000 0x10000, 0x10000000 0x8000"   with search = "ranges"
# control_block = "0x20000400"                              with search = "exact"
# probe = "123456789"                                       to pick one of several probes
```

With `connection = "tcp"`, only `server = "localhost:19021"` is needed: the server chooses the target and where to search.

Modbus sessions look like this:

```toml
[[session]]
type = "modbus"
name = "press-plc"
connection = "tcp"          # tcp, rtu
server = "192.168.1.10"     # port 502 unless you add another, such as :1502
# With connection = "rtu", instead of server:
# port = "COM4"
# baud_rate = 9600
# parity = "none"           # none, even, odd
# stop_bits = 1
# Optional, with these defaults:
timeout_ms = 1000
unit = 1
registers = "holding"       # holding, input, coils, discrete_inputs
start = 0
count = 10
every_ms = 1000
format = "uint16"           # uint16, int16, binary, uint32, int32, float32
word_order = "high_first"   # high_first, low_first
```

Local shells look like this:

```toml
[[session]]
type = "shell"
name = "local"
# Optional. Without them, the default shell in the home folder:
shell = "git_bash"      # powershell, pwsh, cmd, git_bash, wsl; on macOS and Linux a name such as zsh
folder = "~/repos"
```

Which collections are on Auto is stored in `%APPDATA%\piggyterm\settings.toml`, not in the shared files.

## Tabs

A click on a session opens it in a tab with its name in italics, which the next session you click replaces. A double click, on the session or on the tab, keeps the tab. Connecting keeps it too, so a connected session is never replaced.

The space can be split in **sections**, each one with its own tabs. Drag a tab, or a session of the sidebar:

- to a side of a section, to open it in a new section there: left, right, above or below;
- to the middle of a section, to add it to its tabs;
- along the tabs, to change their order.

**Split right** and **Split down**, in the right click menu, do the same without dragging. Drag the bar between two sections to resize them. A section goes away with its last tab. The bar at the bottom, and the sessions you open, belong to the section you clicked last, whose tab has a pink line.

**Duplicate**, in the right click menu of a session, starts a new one with the same settings.

## Finding a serial port

The name of a port can change, for example on another PC. **Find by**, in the session, chooses how to find it again, for serial and Modbus RTU sessions:

- **Port name:** the name, such as `COM7`, whatever device has it.
- **This device:** the USB device with the same serial number. Some cheap adapters have none, and then this choice is missing.
- **This model:** any USB device of the same model, for collections shared by people who each have their own. When several are connected, piggyterm does not guess and asks to leave only one.

Pick the port from the list, and piggyterm reads the rest from the device. In the file it looks like this:

```toml
port = "COM17"              # the name when it was chosen
find_by = "device"          # name, device, model
usb = "0483:3754"           # vendor and product
usb_serial = "002F00343137" # for device
usb_interface = 1           # for devices with several ports
```

## SSH

- **Hosts** from `~/.ssh/config` are listed beside the Host field. Picking one copies its settings into the session. Hosts behind a jump host are not supported.
- **Passwords and passphrases** are asked when connecting, and never written to the collection files. With "Remember" they go to the Windows Credential Manager, under names that start with `piggyterm:`.
- **Keys** can be OpenSSH or PuTTY `.ppk` files. The **SSH agent** can be the OpenSSH one or, on Windows, Pageant.
- **Servers** must be confirmed the first time, unless OpenSSH already knows them. Confirmed ones are in `%APPDATA%\piggyterm\known_hosts`; `~/.ssh` is only read. If the key of a server changes, piggyterm refuses to connect until its old line is removed.
- When the connection drops, piggyterm tries again after 1 second, then more slowly up to every 30 seconds. It stops when the login is refused or the shell ends.

## Local shells

A **Shell** session opens a shell of this PC, chosen among the installed ones: PowerShell, Command Prompt, Git Bash and WSL on Windows, or those of `/etc/shells` on macOS and Linux. The default one is Windows PowerShell on Windows, and the one of your user on macOS and Linux.

- A collection can only name one of these shells, not a command, so one changed by someone else cannot run commands on your PC.
- When the shell ends, for example with `exit`, **Connect** starts a new one.
- Disconnecting ends the shell and what runs in it. So does closing its tab, unless the collection is on Auto.

## Sending

This applies to serial and RTT sessions.

Write a line in the field below the terminal and press Enter. The list beside it picks the line ending, and the up arrow brings back sent lines. Typing in the terminal itself sends each key at once. Either way the terminal shows only what the device sends back. Over RTT, the firmware must read the channel of the session.

**DTR** and **RTS**, beside the field of a connected serial session, turn these two lines on and off. Many boards use them to reset or to start their bootloader. Until you click them they stay as the system sets them, and they go back to that when you disconnect.

## Modbus

A Modbus session is a client. It reads one block of registers at regular intervals and shows it in a table.

- **What to read** is chosen above the table, and takes effect without connecting again. Addresses are counted from 0, so holding register 40001 is 0.
- **To write** a coil or a holding register, click its value, type the new one and press Enter. Escape cancels. A write is sent once and never repeated, and the block is read again after it. One register is written with function 6, and 32-bit values with function 16.
- **Traffic** shows the bytes sent and received. This is also what the log saves.

## Find

**Find**, at the bottom right or with Ctrl+F, searches everything the terminal still holds, up to about 20,000 rows back. The small bar next to it shows how full that history is; when it is full, new output replaces the oldest rows. In a Modbus session it searches the traffic. In SSH and Shell sessions Ctrl+F goes to the program, so use Ctrl+Shift+F.

- Enter goes to older matches, Shift+Enter to newer ones, and Escape closes the search. The match stays selected, ready to be copied.
- **.\*** turns on regular expressions, such as `^\[E\].*sensor \d+` or `failed$`.
- **List** shows below the terminal all the lines that match, and only those. Click one to see it beside the list with the lines before and after it, from 3 to 100 on each side.
- Capital letters matter only if you write some: `error` also finds `ERROR`, while `Error` finds only itself.

## RTT probes

- **J-Link** uses the SEGGER software installed on the PC (64-bit), so its drivers stay as they are. One J-Link session can be connected at a time. piggyterm never updates the firmware of the probe.
- **ST-Link and CMSIS-DAP** use [probe-rs](https://probe.rs) and need no other software than the USB driver of the probe. On Windows, the one for ST-Link comes from [st.com](https://www.st.com). Target names differ from the SEGGER ones.

### Virtual terminals

Firmware that uses `SEGGER_RTT_SetTerminal` or `SEGGER_RTT_TerminalOut` splits one channel into up to 16 terminals. They are shown together, and text that is not from terminal 0 starts with its label, such as `[1]`.

## Bytes

**Hex**, at the bottom right of serial and RTT sessions, shows the last 320,000 bytes received as hexadecimal numbers, with their characters beside them. The ones that came before you turned it on are there too.

**Clear** forgets the output of a session, both text and bytes. The line of the cursor stays, as it may be a prompt, and so do the logs.

## Time of each line

**Time**, at the bottom right, shows beside each line when its first character came, on the clock of this PC. It is off until you turn it on, for one session at a time, and SSH and Shell sessions do not have it. Lines that came before you turned it on have their time too. The times are not part of the text, so copying and searching work as before. The choice is stored in `settings.toml`, not in the shared files.

## Logs

**Log > Save to file**, at the bottom right, saves what a session receives while it is connected. Each line gets its date and time, and colors are removed. What you type is saved only if the device sends it back. **Show file** opens the folder.

Logs are in `%APPDATA%\piggyterm\logs\<collection>`, with one file per session and day. They are never deleted automatically. The choice is stored in `settings.toml`, not in the shared files.

## Shortcuts

| Keys | Action |
|---|---|
| Ctrl+Shift+T | New session |
| Ctrl+Shift+W | Close tab, and disconnect unless its collection is on Auto |
| Ctrl+F | Find in the output, except in SSH and Shell sessions |
| Ctrl+Shift+F | Find in the output, in all sessions |
| Ctrl+Tab | Next tab of the section |
| Ctrl+Plus / Minus / 0 | Larger, smaller or normal text in the terminals |
| Ctrl+C | Copy the selection, or interrupt when nothing is selected |
| Ctrl+V | Paste |
| Right click | Copy the selection, or paste |
| Shift+PageUp / PageDown | Scroll the history |

On macOS, use Cmd+T, Cmd+W, Cmd+F, Cmd+C and Cmd+V, and Cmd+Plus, Minus or 0. Ctrl+C always interrupts.

## New versions

When it starts, piggyterm asks GitHub for the number of the latest version, and shows a line at the bottom of the sidebar if it is newer. It sends nothing about you or your sessions, and it never downloads anything by itself.

Click the line to update: piggyterm downloads the new version from GitHub, checks the file, and takes the new version from the next start, or at once with **Restart to update**. Your sessions stay open until then. If it cannot write in its own folder, it opens the page of the release instead. On macOS, move piggyterm to Applications first.

To stop looking for new versions, right click the logo and clear **Look for new versions**.

## License

[MIT](LICENSE)
