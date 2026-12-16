//! Win32 damage overlay. Reads live snapshots from its collector child's stdout and draws
//! per-operator damage in click-through windows following the game. Edit mode lets the user
//! move and scale widgets. Disk recording is optional and not a data source for the overlay.
//! Runs on Windows and inside the game's Wine/Proton session.
#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod camera;
#[cfg(windows)]
#[path = "../../../src/camera_link.rs"]
pub mod camera_link;
mod capture;
#[cfg(any(windows, test))]
#[path = "../../../src/clients.rs"]
mod clients;
mod config;
mod names;
mod options;
mod placement;
#[path = "../../../src/protocol.rs"]
mod protocol;
mod status;
mod text;
mod view;

#[cfg(windows)]
mod app;
#[cfg(windows)]
mod collector;
#[cfg(windows)]
mod game;
#[cfg(windows)]
mod paint;
#[cfg(windows)]
mod widget;

#[cfg(windows)]
fn main() {
    app::main();
}

/// NUL-terminated UTF-16 for Win32 string parameters.
#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("arknights-damage-overlay runs on Windows or inside the game's Wine/Proton session.");
    std::process::exit(1);
}
