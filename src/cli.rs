//! Command-line interface definition.

use std::path::PathBuf;

use clap::Parser;

/// Keeps your Downloads folder tidy by sorting files into category folders
/// (Images, Documents, Videos, Audio, Archives, Installers, Code, Other).
#[derive(Parser, Debug, Clone, Default)]
#[command(
    name = "auto-file-organizer",
    version,
    about,
    after_help = "EXAMPLES:\n  \
        auto-file-organizer                     Sort your Downloads folder\n  \
        auto-file-organizer --dry-run           Preview what would be moved\n  \
        auto-file-organizer D:\\Inbox --watch    Sort D:\\Inbox continuously\n  \
        auto-file-organizer --undo              Put the last batch back"
)]
pub struct Cli {
    /// Folder to organize [default: your Downloads folder]
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,

    /// Show what would be moved without touching any files
    #[arg(short = 'n', long)]
    pub dry_run: bool,

    /// Keep running and sort new files as soon as downloads finish
    #[arg(short, long, conflicts_with = "undo")]
    pub watch: bool,

    /// Move the files from the most recent run back where they came from
    #[arg(short, long, conflicts_with = "path")]
    pub undo: bool,

    /// Use this config file [default: %APPDATA%\auto-file-organizer\config.toml]
    #[arg(short, long, value_name = "FILE")]
    pub config: Option<PathBuf>,

    /// Use this undo-history file [default: %LOCALAPPDATA%\auto-file-organizer\history.json]
    #[arg(long, value_name = "FILE")]
    pub history: Option<PathBuf>,

    /// Also append plain-text output to this log file
    #[arg(long, value_name = "FILE")]
    pub log_file: Option<PathBuf>,

    /// Only print warnings and errors
    #[arg(short, long, conflicts_with = "verbose")]
    pub quiet: bool,

    /// Also list skipped files and the reason they were skipped
    #[arg(short, long)]
    pub verbose: bool,

    /// Disable coloured output (also honours the NO_COLOR variable)
    #[arg(long)]
    pub no_color: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_flags() {
        let cli = Cli::try_parse_from(["afo", "C:\\Users\\me\\Downloads", "--dry-run", "--watch"])
            .unwrap();
        assert!(cli.dry_run && cli.watch && !cli.undo);
        assert_eq!(cli.path.unwrap(), PathBuf::from("C:\\Users\\me\\Downloads"));
    }

    #[test]
    fn rejects_conflicting_flags() {
        assert!(Cli::try_parse_from(["afo", "--undo", "--watch"]).is_err());
        assert!(Cli::try_parse_from(["afo", "some/path", "--undo"]).is_err());
        assert!(Cli::try_parse_from(["afo", "-q", "-v"]).is_err());
    }
}
