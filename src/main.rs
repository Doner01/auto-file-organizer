//! Console executable: `auto-file-organizer.exe`.

use std::process::ExitCode;

fn main() -> ExitCode {
    auto_file_organizer::app::main_entry(auto_file_organizer::app::Frontend::Console)
}
