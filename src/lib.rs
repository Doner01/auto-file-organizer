//! Auto File Organizer: sorts a folder (by default your Downloads folder)
//! into category sub-folders, safely.
//!
//! * [`config`]: sorting rules loaded from `config.toml`
//! * [`organizer`]: one sorting pass over a folder
//! * [`fsops`]: no-overwrite moves, duplicate naming, hidden/in-use checks
//! * [`history`]: JSON undo log
//! * [`watch`]: real-time watch mode
//! * [`app`]: the command-line program itself

pub mod app;
pub mod cli;
pub mod config;
pub mod error;
pub mod fsops;
pub mod history;
pub mod logger;
pub mod organizer;
pub mod watch;

pub use config::Config;
pub use error::{Error, Result};
pub use organizer::{organize, Options, Report, SkipReason};
