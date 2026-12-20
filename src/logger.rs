//! Console output (coloured) with an optional plain-text log file.

use std::fmt::Display;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use colored::Colorize;

use crate::error::{IoContext, Result};
use crate::history::now_unix;

/// Log files larger than this are rotated to `<name>.old` on startup.
const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

/// Writes messages to the terminal and, optionally, to a log file.
pub struct Logger {
    quiet: bool,
    verbose: bool,
    file: Option<Mutex<File>>,
}

impl Logger {
    /// Creates a logger. `log_file`, if given, is opened in append mode.
    pub fn new(quiet: bool, verbose: bool, log_file: Option<&Path>) -> Result<Self> {
        let file = match log_file {
            Some(path) => Some(Mutex::new(open_log(path)?)),
            None => None,
        };
        Ok(Self {
            quiet,
            verbose,
            file,
        })
    }

    /// Normal progress output (hidden with `--quiet`).
    pub fn info(&self, msg: impl Display) {
        let msg = msg.to_string();
        if !self.quiet {
            println!("{msg}");
        }
        self.to_file("INFO", &msg);
    }

    /// Extra detail (shown only with `--verbose`).
    pub fn detail(&self, msg: impl Display) {
        if self.verbose {
            let msg = msg.to_string();
            println!("{msg}");
            self.to_file("DEBUG", &msg);
        }
    }

    /// Warnings are always shown, on stderr.
    pub fn warn(&self, msg: impl Display) {
        let msg = format!("{} {msg}", "warning:".yellow().bold());
        eprintln!("{msg}");
        self.to_file("WARN", &msg);
    }

    /// Errors are always shown, on stderr.
    pub fn error(&self, msg: impl Display) {
        let msg = format!("{} {msg}", "error:".red().bold());
        eprintln!("{msg}");
        self.to_file("ERROR", &msg);
    }

    pub fn is_verbose(&self) -> bool {
        self.verbose
    }

    fn to_file(&self, level: &str, msg: &str) {
        let Some(file) = &self.file else { return };
        let Ok(mut file) = file.lock() else { return };
        let stamp = format_utc(now_unix());
        for line in strip_ansi(msg).lines().filter(|l| !l.trim().is_empty()) {
            let _ = writeln!(file, "{stamp} {level:<5} {line}");
        }
        let _ = file.flush();
    }
}

fn open_log(path: &Path) -> Result<File> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .context(|| format!("cannot create log folder {}", parent.display()))?;
    }
    if fs::metadata(path).is_ok_and(|m| m.len() > MAX_LOG_BYTES) {
        let _ = fs::rename(path, path.with_extension("log.old"));
    }
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .context(|| format!("cannot open log file {}", path.display()))
}

/// Removes ANSI colour escape sequences (`ESC [ … letter`).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Formats Unix seconds as `YYYY-MM-DD HH:MM:SS UTC` (no external crates).
pub fn format_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil-from-days algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        rem / 3_600,
        (rem % 3_600) / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_utc_dates() {
        assert_eq!(format_utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(format_utc(951_782_400), "2000-02-29 00:00:00 UTC");
        assert_eq!(format_utc(1_798_216_496), "2026-12-25 16:34:56 UTC");
    }

    #[test]
    fn strips_ansi_codes() {
        assert_eq!(strip_ansi("\u{1b}[1;31merror:\u{1b}[0m bad"), "error: bad");
        assert_eq!(strip_ansi("plain"), "plain");
    }

    #[test]
    fn writes_plain_text_log_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("logs").join("organizer.log");
        let logger = Logger::new(true, false, Some(&path)).unwrap();
        logger.info(format!("moved {}", "x".green()));
        logger.detail("hidden unless verbose");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("INFO  moved x"), "{text}");
        assert!(!text.contains('\u{1b}'));
        assert!(!text.contains("hidden unless verbose"));
    }
}
