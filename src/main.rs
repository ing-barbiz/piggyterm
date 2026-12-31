#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod connection;
mod dialogs;
mod hex;
mod keys;
mod layout;
mod log;
mod modbus;
mod platform;
mod rtt;
mod search;
mod serial;
mod session;
mod shell;
mod ssh;
mod storage;
mod tcp;
mod terminal;
mod theme;
mod times;
mod update;
mod usb;
mod widgets;

use eframe::egui;

fn main() -> eframe::Result {
    update::prepare();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("piggyterm")
            .with_app_id("piggyterm")
            .with_icon(widgets::icon())
            .with_inner_size([1180.0, 740.0])
            .with_min_inner_size([720.0, 640.0]),
        ..Default::default()
    };
    let result = eframe::run_native(
        "piggyterm",
        options,
        Box::new(|cc| {
            platform::darken(cc);
            Ok(Box::new(app::App::from_args(&cc.egui_ctx)))
        }),
    );
    // After the sessions have left their ports and files.
    update::finish();
    result
}
