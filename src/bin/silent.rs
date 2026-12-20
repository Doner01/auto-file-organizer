//! Windowless executable: `auto-file-organizer-silent.exe`.
//!
//! Identical to the console program, but built for the Windows GUI subsystem
//! so no console window appears when it is started at login. Output goes to
//! `%LOCALAPPDATA%\auto-file-organizer\organizer.log` unless `--log-file` is given.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    auto_file_organizer::app::main_entry(auto_file_organizer::app::Frontend::Silent)
}
