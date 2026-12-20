//! Error type shared by the whole crate.

use std::fmt;
use std::io;

/// Everything that can go wrong at the application level.
///
/// Per-file problems (a single file that cannot be moved) are *not* errors of
/// this type: they are collected in the run report so one bad file never
/// aborts a whole batch.
#[derive(Debug)]
pub enum Error {
    /// An I/O operation failed; `context` says what we were trying to do.
    Io { context: String, source: io::Error },
    /// The configuration file is invalid.
    Config(String),
    /// The undo history file is unreadable or corrupt.
    History(String),
    /// The file-system watcher failed.
    Watch(String),
    /// Anything else (e.g. a missing default folder).
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io { context, source } => write!(f, "{context}: {source}"),
            Error::Config(msg) => write!(f, "invalid configuration: {msg}"),
            Error::History(msg) => write!(f, "undo history: {msg}"),
            Error::Watch(msg) => write!(f, "watch mode: {msg}"),
            Error::Other(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Crate-wide result alias.
pub type Result<T> = std::result::Result<T, Error>;

/// Adds human-readable context to `io::Result`s.
pub(crate) trait IoContext<T> {
    fn context<F: FnOnce() -> String>(self, f: F) -> Result<T>;
}

impl<T> IoContext<T> for io::Result<T> {
    fn context<F: FnOnce() -> String>(self, f: F) -> Result<T> {
        self.map_err(|source| Error::Io {
            context: f(),
            source,
        })
    }
}
