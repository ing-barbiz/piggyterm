//! Colors of the title bar, which Windows draws.

use eframe::egui::Color32;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::theme;

const DARK_MODE: u32 = 20;
const CAPTION_COLOR: u32 = 35;
const TEXT_COLOR: u32 = 36;

#[link(name = "dwmapi")]
unsafe extern "system" {
    fn DwmSetWindowAttribute(window: isize, attribute: u32, value: *const u32, size: u32) -> i32;
}

/// Without a fixed color, Windows can draw white buttons on a light bar.
pub fn darken(window: &impl HasWindowHandle) {
    let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|h| h.as_raw()) else {
        return;
    };
    let color = |c: Color32| u32::from_le_bytes([c.r(), c.g(), c.b(), 0]);
    for (attribute, value) in [(DARK_MODE, 1), (CAPTION_COLOR, color(theme::PANEL)), (TEXT_COLOR, color(theme::TEXT))] {
        // SAFETY: the window is alive, and every value is 4 bytes long. Windows 10 refuses the
        // colors, and its dark mode is enough there.
        unsafe { DwmSetWindowAttribute(handle.hwnd.get(), attribute, &value, 4) };
    }
}
