//! Ties the CLI, config, organizer, history and watcher together.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Parser;
use colored::Colorize;

use crate::cli::Cli;
use crate::config::Config;
use crate::error::{Error, Result};
use crate::history::{self, undo_last, UndoReport};
use crate::logger::{format_utc, Logger};
use crate::organizer::{organize, Options, PlannedMove, Report};
use crate::watch::watch_loop;

/// Folder name used under `%APPDATA%` / `%LOCALAPPDATA%`.
pub const APP_DIR: &str = "auto-file-organizer";

/// Exit code when the run finished but some files could not be moved.
pub const EXIT_PARTIAL: u8 = 2;

/// Which executable is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frontend {
    /// Normal console program.
    Console,
    /// Windowless build for startup tasks: no colours, logs to a file by default.
    Silent,
}

/// Entry point shared by both binaries.
pub fn main_entry(frontend: Frontend) -> ExitCode {
    run(Cli::parse(), frontend)
}

/// Runs the program with already-parsed arguments.
pub fn run(cli: Cli, frontend: Frontend) -> ExitCode {
    setup_colors(cli.no_color || frontend == Frontend::Silent);

    let log_path = cli.log_file.clone().or_else(|| match frontend {
        Frontend::Silent => default_log_path(),
        Frontend::Console => None,
    });
    let logger = match Logger::new(cli.quiet, cli.verbose, log_path.as_deref()) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("{} {e}", "error:".red().bold());
            return ExitCode::FAILURE;
        }
    };
    match execute(&cli, &logger, log_path) {
        Ok(code) => code,
        Err(e) => {
            logger.error(e);
            ExitCode::FAILURE
        }
    }
}

fn setup_colors(disable: bool) {
    #[cfg(windows)]
    {
        // Enable ANSI escape processing on the Windows console.
        if colored::control::set_virtual_terminal(true).is_err() {
            colored::control::set_override(false);
        }
    }
    if disable {
        colored::control::set_override(false);
    }
}

fn app_file(base: Option<PathBuf>, file: &str, what: &str, flag: &str) -> Result<PathBuf> {
    base.map(|b| b.join(APP_DIR).join(file)).ok_or_else(|| {
        Error::Other(format!(
            "cannot determine the default {what} location; pass {flag}"
        ))
    })
}

/// `%APPDATA%\auto-file-organizer\config.toml` on Windows.
pub fn default_config_path() -> Result<PathBuf> {
    app_file(
        dirs::config_dir(),
        "config.toml",
        "config",
        "--config <FILE>",
    )
}

/// `%LOCALAPPDATA%\auto-file-organizer\history.json` on Windows.
pub fn default_history_path() -> Result<PathBuf> {
    app_file(
        dirs::data_local_dir(),
        "history.json",
        "history",
        "--history <FILE>",
    )
}

/// `%LOCALAPPDATA%\auto-file-organizer\organizer.log` on Windows.
pub fn default_log_path() -> Option<PathBuf> {
    dirs::data_local_dir().map(|d| d.join(APP_DIR).join("organizer.log"))
}

fn resolve_root(path: Option<&Path>) -> Result<PathBuf> {
    let root = match path {
        Some(p) => p.to_path_buf(),
        None => dirs::download_dir().ok_or_else(|| {
            Error::Other("cannot find your Downloads folder; pass a folder path".into())
        })?,
    };
    let root = std::path::absolute(&root).map_err(|e| Error::Io {
        context: format!("invalid folder {}", root.display()),
        source: e,
    })?;
    if !root.is_dir() {
        return Err(Error::Other(format!(
            "{} does not exist or is not a folder",
            root.display()
        )));
    }
    Ok(root)
}

fn execute(cli: &Cli, logger: &Logger, log_path: Option<PathBuf>) -> Result<ExitCode> {
    let history_path = match &cli.history {
        Some(p) => p.clone(),
        None => default_history_path()?,
    };

    if cli.undo {
        let report = undo_last(&history_path, cli.dry_run)?;
        print_undo(logger, &report);
        return Ok(exit_code(report.errors.is_empty()));
    }

    let config_path = match &cli.config {
        Some(p) => p.clone(),
        None => default_config_path()?,
    };
    let (config, created) = Config::load_or_create(&config_path)?;
    let root = resolve_root(cli.path.as_deref())?;

    logger.info(format!(
        "{} {}",
        "Auto File Organizer".bold(),
        concat!("v", env!("CARGO_PKG_VERSION")).dimmed()
    ));
    logger.info(format!("  Folder: {}", root.display()));
    let note = if created {
        " (created with defaults)"
    } else {
        ""
    };
    logger.info(format!(
        "  Config: {}{}",
        config_path.display(),
        note.green()
    ));
    if cli.dry_run {
        logger.info(
            "  DRY RUN: nothing will be moved or created"
                .yellow()
                .bold()
                .to_string(),
        );
    }
    logger.info("");

    let mut exclude: Vec<PathBuf> = vec![config_path, history_path.clone()];
    exclude.extend(log_path);
    exclude.extend(std::env::current_exe().ok());
    let opts = Options {
        dry_run: cli.dry_run,
        exclude: exclude
            .into_iter()
            .map(|p| std::path::absolute(&p).unwrap_or(p))
            .collect(),
    };

    if cli.watch {
        run_watch(&root, &config, &opts, &history_path, logger)?;
        return Ok(ExitCode::SUCCESS);
    }

    let report = organize(&root, &config, &opts)?;
    print_moves(logger, &root, &report.moved);
    print_problems(logger, &report);
    save_history(logger, &root, &report, &history_path);
    print_summary(logger, &report);
    Ok(exit_code(report.errors.is_empty()))
}

fn run_watch(
    root: &Path,
    config: &Config,
    opts: &Options,
    history_path: &Path,
    logger: &Logger,
) -> Result<()> {
    logger.info(format!(
        "{} {} {}",
        "Watching".cyan().bold(),
        root.display(),
        "(press Ctrl+C to stop)".dimmed()
    ));
    // In dry-run mode the same files are planned on every pass; announce each once.
    let mut announced: HashSet<PathBuf> = HashSet::new();

    let pass = || -> bool {
        let report = match organize(root, config, opts) {
            Ok(r) => r,
            Err(e) => {
                logger.error(e);
                return true; // try again later
            }
        };
        let fresh: Vec<PlannedMove> = report
            .moved
            .iter()
            .filter(|m| !opts.dry_run || announced.insert(m.from.clone()))
            .cloned()
            .collect();
        print_moves(logger, root, &fresh);
        print_problems(logger, &report);
        save_history(logger, root, &report, history_path);
        if !fresh.is_empty() {
            let verb = if opts.dry_run { "would sort" } else { "sorted" };
            logger.info(format!(
                "{} {verb} {}",
                format!("[{}]", format_utc(history::now_unix())).dimmed(),
                plural(fresh.len(), "file")
            ));
        }
        report.has_transient_skips()
    };
    watch_loop(root, config, logger, pass, || false)
}

fn save_history(logger: &Logger, root: &Path, report: &Report, history_path: &Path) {
    if let Some(batch) = report.to_batch(root) {
        if let Err(e) = history::record_batch(history_path, batch) {
            logger.error(format!(
                "files were moved but the undo log could not be saved: {e}"
            ));
        }
    }
}

fn exit_code(ok: bool) -> ExitCode {
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(EXIT_PARTIAL)
    }
}

fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("{n} {word}")
    } else {
        format!("{n} {word}s")
    }
}

fn display_name(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.display().to_string())
}

fn relative(p: &Path, base: &Path) -> String {
    p.strip_prefix(base).unwrap_or(p).display().to_string()
}

fn print_moves(logger: &Logger, root: &Path, moves: &[PlannedMove]) {
    let width = moves.iter().map(|m| m.category.len()).max().unwrap_or(0);
    for m in moves {
        let mut line = format!(
            "  {}  {} {} {}",
            format!("{:<width$}", m.category).cyan(),
            display_name(&m.from),
            "->".dimmed(),
            relative(&m.to, root)
        );
        if m.renamed() {
            line.push_str(&format!(" {}", "(renamed: name already taken)".yellow()));
        }
        logger.info(line);
    }
}

fn print_problems(logger: &Logger, report: &Report) {
    if logger.is_verbose() {
        for (path, reason) in &report.skipped {
            logger.detail(format!(
                "  {}  {} ({reason})",
                "skipped".dimmed(),
                display_name(path)
            ));
        }
    }
    for (path, msg) in &report.errors {
        logger.error(format!("could not move {}: {msg}", display_name(path)));
    }
}

fn print_summary(logger: &Logger, report: &Report) {
    let moved = report.moved.len();
    let renamed = report.moved.iter().filter(|m| m.renamed()).count();
    if moved == 0 && report.errors.is_empty() {
        let mut msg = "Nothing to organize: the folder is already tidy."
            .green()
            .to_string();
        if !report.skipped.is_empty() {
            msg.push_str(&format!(
                " ({} skipped{})",
                plural(report.skipped.len(), "file"),
                if logger.is_verbose() {
                    ""
                } else {
                    "; use --verbose to see why"
                }
            ));
        }
        logger.info(msg);
        return;
    }
    let verb = if report.dry_run {
        "Would move"
    } else {
        "Moved"
    };
    let mut msg = format!("{verb} {}", plural(moved, "file"));
    if renamed > 0 {
        msg.push_str(&format!(" ({renamed} renamed)"));
    }
    msg.push_str(&format!(
        ", skipped {}, {}.",
        report.skipped.len(),
        plural(report.errors.len(), "error")
    ));
    logger.info("");
    if report.errors.is_empty() {
        logger.info(msg.green().bold().to_string());
    } else {
        logger.info(msg.yellow().bold().to_string());
    }
    if report.dry_run {
        logger.info("Run again without --dry-run to apply.".dimmed().to_string());
    } else if moved > 0 {
        logger.info(
            "Changed your mind? Run with --undo to put them back."
                .dimmed()
                .to_string(),
        );
    }
}

fn print_undo(logger: &Logger, report: &UndoReport) {
    let Some(ts) = report.batch_timestamp else {
        logger.info("Nothing to undo: the history is empty.".green().to_string());
        return;
    };
    let total = report.restored.len() + report.missing.len() + report.errors.len();
    let heading = if report.dry_run {
        "DRY RUN: would undo"
    } else {
        "Undoing"
    };
    logger.info(format!(
        "{} the batch from {} ({})",
        heading.bold(),
        format_utc(ts),
        plural(total, "file")
    ));
    for r in &report.restored {
        let base = r.to.parent().unwrap_or(Path::new(""));
        let mut line = format!(
            "  {}  {} {} {}",
            "restore".cyan(),
            relative(&r.from, base),
            "->".dimmed(),
            display_name(&r.to)
        );
        if r.renamed() {
            line.push_str(&format!(
                " {}",
                "(renamed: original name is taken)".yellow()
            ));
        }
        logger.info(line);
    }
    for path in &report.missing {
        logger.warn(format!("{} is no longer there; skipped", path.display()));
    }
    for (path, msg) in &report.errors {
        logger.error(format!("could not restore {}: {msg}", path.display()));
    }
    for dir in &report.removed_dirs {
        logger.detail(format!(
            "  {}  {}",
            "removed empty folder".dimmed(),
            dir.display()
        ));
    }
    logger.info("");
    let verb = if report.dry_run {
        "Would restore"
    } else {
        "Restored"
    };
    let msg = format!("{verb} {}.", plural(report.restored.len(), "file"));
    if report.errors.is_empty() && report.missing.is_empty() {
        logger.info(msg.green().bold().to_string());
    } else {
        logger.info(msg.yellow().bold().to_string());
    }
    if !report.errors.is_empty() && !report.dry_run {
        logger.info(
            "Files that could not be restored were kept in the history; run --undo again to retry."
                .dimmed()
                .to_string(),
        );
    }
}
