//! Win32 damage overlay. Starts `arknights-damage-collector` as a child process, follows the
//! JSONL capture it writes, and draws per-operator damage in widgets: click-through layered
//! windows following the game window, which edit mode lets the user move and scale. Runs
//! on Windows and inside the game's Wine/Proton session.
#![cfg_attr(windows, windows_subsystem = "windows")]
#![cfg_attr(not(windows), allow(dead_code))]

mod camera;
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
