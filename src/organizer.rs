//! Scans a folder and moves each file into its category folder.

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::error::{IoContext, Result};
use crate::fsops::{
    is_hidden, is_in_use, move_no_clobber, path_exists, path_key, unique_destination,
};
use crate::history::{Batch, MoveRecord};

/// How many times to pick a new name if another process grabs ours first.
const MAX_NAME_RETRIES: usize = 32;

/// Why a file was left where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum SkipReason {
    /// Symbolic link or junction; never followed or moved.
    Symlink,
    /// One of our own files (the running executable, config, history, log).
    Excluded,
    /// Listed in `ignore_files` / `ignore_prefixes`.
    Ignored,
    /// An unfinished download such as `*.crdownload` or `*.part`.
    Incomplete,
    /// Hidden or system file.
    Hidden,
    /// A companion like `file.pdf.part` exists, so the download is still running.
    DownloadInProgress,
    /// Another program has the file open.
    InUse,
    /// File name is not valid Unicode, so it cannot be renamed safely.
    UnsupportedName,
}

impl SkipReason {
    /// Transient reasons are worth retrying later (used by watch mode).
    pub fn is_transient(self) -> bool {
        matches!(self, SkipReason::InUse | SkipReason::DownloadInProgress)
    }
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            SkipReason::Symlink => "symbolic link",
            SkipReason::Excluded => "organizer's own file",
            SkipReason::Ignored => "ignored by config",
            SkipReason::Incomplete => "incomplete download",
            SkipReason::Hidden => "hidden/system file",
            SkipReason::DownloadInProgress => "download still in progress",
            SkipReason::InUse => "in use by another program",
            SkipReason::UnsupportedName => "unsupported file name",
        })
    }
}

/// A file that was (or, in dry-run mode, would be) moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedMove {
    pub from: PathBuf,
    pub to: PathBuf,
    pub category: String,
}

impl PlannedMove {
    /// True if the file had to get a new name to avoid a clash.
    pub fn renamed(&self) -> bool {
        self.from.file_name() != self.to.file_name()
    }
}

/// Options for a single organize pass.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Plan only; do not create folders or move files.
    pub dry_run: bool,
    /// Paths that must never be moved (our executable, config, logs…).
    pub exclude: Vec<PathBuf>,
}

/// The outcome of one organize pass.
#[derive(Debug, Default)]
pub struct Report {
    pub dry_run: bool,
    pub moved: Vec<PlannedMove>,
    pub skipped: Vec<(PathBuf, SkipReason)>,
    pub errors: Vec<(PathBuf, String)>,
    /// Category folders created (or that would be created).
    pub created_dirs: Vec<PathBuf>,
}

impl Report {
    /// True if some files were skipped for a reason that may clear up soon.
    pub fn has_transient_skips(&self) -> bool {
        self.skipped.iter().any(|(_, r)| r.is_transient())
    }

    /// Converts a real (non-dry-run) report into an undo-history batch.
    pub fn to_batch(&self, root: &Path) -> Option<Batch> {
        if self.dry_run || self.moved.is_empty() {
            return None;
        }
        let moves = self
            .moved
            .iter()
            .map(|m| MoveRecord {
                from: m.from.clone(),
                to: m.to.clone(),
            })
            .collect();
        Some(Batch::new(
            root.to_path_buf(),
            moves,
            self.created_dirs.clone(),
        ))
    }
}

/// Sorts the files directly inside `root` (sub-folders are left alone).
///
/// Never overwrites anything: if the destination name is taken, the file is
/// renamed `name (1).ext`, `name (2).ext`, … Per-file failures are recorded
/// in the report instead of aborting the run.
pub fn organize(root: &Path, config: &Config, opts: &Options) -> Result<Report> {
    let mut report = Report {
        dry_run: opts.dry_run,
        ..Report::default()
    };

    let mut paths = Vec::new();
    let mut names_lower = HashSet::new();
    let entries =
        fs::read_dir(root).context(|| format!("cannot read folder {}", root.display()))?;
    for entry in entries {
        match entry {
            Ok(entry) => {
                names_lower.insert(entry.file_name().to_string_lossy().to_lowercase());
                paths.push(entry.path());
            }
            Err(e) => report.errors.push((root.to_path_buf(), e.to_string())),
        }
    }
    paths.sort();

    let excluded: HashSet<String> = opts.exclude.iter().map(|p| path_key(p)).collect();
    let mut reserved: HashSet<String> = HashSet::new();
    let mut known_dirs: HashSet<String> = HashSet::new();

    for path in paths {
        let meta = match fs::symlink_metadata(&path) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue, // vanished meanwhile
            Err(e) => {
                report.errors.push((path, e.to_string()));
                continue;
            }
        };
        if meta.is_dir() {
            continue;
        }
        if let Some(reason) = skip_reason(&path, &meta, config, &names_lower, &excluded) {
            report.skipped.push((path, reason));
            continue;
        }
        // `skip_reason` guarantees a UTF-8 name.
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        let category = config.category_for(&name).to_owned();
        let dest_dir = root.join(&category);

        if let Err(msg) = ensure_dir(&dest_dir, opts.dry_run, &mut known_dirs, &mut report) {
            report.errors.push((path, msg));
            continue;
        }

        if opts.dry_run {
            let to = unique_destination(&dest_dir, &name, |p| {
                reserved.contains(&path_key(p)) || path_exists(p)
            });
            reserved.insert(path_key(&to));
            report.moved.push(PlannedMove {
                from: path,
                to,
                category,
            });
            continue;
        }

        let mut outcome = Err("could not find a free file name".to_owned());
        for _ in 0..MAX_NAME_RETRIES {
            let to = unique_destination(&dest_dir, &name, |p| {
                reserved.contains(&path_key(p)) || path_exists(p)
            });
            match move_no_clobber(&path, &to) {
                Ok(()) => {
                    outcome = Ok(to);
                    break;
                }
                // Someone created that name between our check and the move.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    reserved.insert(path_key(&to));
                }
                Err(e) => {
                    outcome = Err(e.to_string());
                    break;
                }
            }
        }
        match outcome {
            Ok(to) => report.moved.push(PlannedMove {
                from: path,
                to,
                category,
            }),
            Err(msg) => report.errors.push((path, msg)),
        }
    }
    Ok(report)
}

fn ensure_dir(
    dir: &Path,
    dry_run: bool,
    known: &mut HashSet<String>,
    report: &mut Report,
) -> std::result::Result<(), String> {
    let key = path_key(dir);
    if known.contains(&key) {
        return Ok(());
    }
    match fs::metadata(dir) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => {
            return Err(format!(
                "{} exists but is not a folder",
                dir.file_name().unwrap_or_default().to_string_lossy()
            ))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if !dry_run {
                fs::create_dir(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
            }
            report.created_dirs.push(dir.to_path_buf());
        }
        Err(e) => return Err(e.to_string()),
    }
    known.insert(key);
    Ok(())
}

fn skip_reason(
    path: &Path,
    meta: &fs::Metadata,
    config: &Config,
    names_lower: &HashSet<String>,
    excluded: &HashSet<String>,
) -> Option<SkipReason> {
    if meta.file_type().is_symlink() {
        return Some(SkipReason::Symlink);
    }
    if excluded.contains(&path_key(path)) {
        return Some(SkipReason::Excluded);
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return Some(SkipReason::UnsupportedName);
    };
    let lower = name.to_lowercase();
    if config.is_ignored_name(&lower) {
        return Some(SkipReason::Ignored);
    }
    if config.is_incomplete(&lower) {
        return Some(SkipReason::Incomplete);
    }
    if config.skip_hidden && is_hidden(path, meta) {
        return Some(SkipReason::Hidden);
    }
    if config
        .ignore_extensions
        .iter()
        .any(|ext| names_lower.contains(&format!("{lower}.{ext}")))
    {
        return Some(SkipReason::DownloadInProgress);
    }
    if is_in_use(path) {
        return Some(SkipReason::InUse);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        fs::write(&p, body).unwrap();
        p
    }

    fn run(root: &Path, dry_run: bool) -> Report {
        let opts = Options {
            dry_run,
            exclude: vec![],
        };
        organize(root, &Config::default(), &opts).unwrap()
    }

    #[test]
    fn sorts_files_into_category_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for name in [
            "photo.JPG",
            "paper.pdf",
            "movie.mp4",
            "song.mp3",
            "pack.zip",
            "setup.msi",
            "app.py",
            "notes",
        ] {
            touch(root, name, name);
        }
        fs::create_dir(root.join("Existing folder")).unwrap();

        let r = run(root, false);
        assert_eq!(r.moved.len(), 8, "{r:?}");
        assert!(r.errors.is_empty());
        for (cat, name) in [
            ("Images", "photo.JPG"),
            ("Documents", "paper.pdf"),
            ("Videos", "movie.mp4"),
            ("Audio", "song.mp3"),
            ("Archives", "pack.zip"),
            ("Installers", "setup.msi"),
            ("Code", "app.py"),
            ("Other", "notes"),
        ] {
            let moved = root.join(cat).join(name);
            assert_eq!(fs::read_to_string(&moved).unwrap(), name);
            assert!(!root.join(name).exists());
        }
        // Folders are never touched.
        assert!(root.join("Existing folder").is_dir());
        assert_eq!(r.created_dirs.len(), 8);
    }

    #[test]
    fn renames_duplicates_instead_of_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("Documents")).unwrap();
        touch(&root.join("Documents"), "report.pdf", "original");
        touch(&root.join("Documents"), "report (1).pdf", "first copy");
        touch(root, "report.pdf", "second copy");

        let r = run(root, false);
        assert_eq!(r.moved.len(), 1);
        assert!(r.moved[0].renamed());
        let docs = root.join("Documents");
        assert_eq!(
            fs::read_to_string(docs.join("report.pdf")).unwrap(),
            "original"
        );
        assert_eq!(
            fs::read_to_string(docs.join("report (1).pdf")).unwrap(),
            "first copy"
        );
        assert_eq!(
            fs::read_to_string(docs.join("report (2).pdf")).unwrap(),
            "second copy"
        );
    }

    #[test]
    fn dry_run_changes_nothing_but_plans_everything() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir(root.join("Documents")).unwrap();
        touch(&root.join("Documents"), "a.pdf", "old");
        touch(root, "a.pdf", "new");
        touch(root, "a (1).pdf", "new 1");
        touch(root, "pic.png", "img");

        let r = run(root, true);
        assert!(r.dry_run);
        let plan: Vec<_> = r
            .moved
            .iter()
            .map(|m| m.to.strip_prefix(root).unwrap().to_path_buf())
            .collect();
        // "a (1).pdf" is planned first (sorted order), so "a.pdf" must skip
        // both the existing "a.pdf" and the planned "a (1).pdf".
        assert_eq!(
            plan,
            [
                Path::new("Documents").join("a (1).pdf"),
                Path::new("Documents").join("a (2).pdf"),
                Path::new("Images").join("pic.png"),
            ]
        );
        assert_eq!(r.created_dirs, [root.join("Images")]);
        // Nothing actually happened.
        assert!(root.join("a.pdf").exists());
        assert!(root.join("a (1).pdf").exists());
        assert!(root.join("pic.png").exists());
        assert!(!root.join("Images").exists());
        assert!(r.to_batch(root).is_none());
    }

    #[test]
    fn skips_incomplete_hidden_ignored_and_in_progress_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(root, "big.iso.crdownload", "");
        touch(root, "video.mkv.part", "");
        touch(root, "video.mkv", ""); // Firefox placeholder while .part exists
        touch(root, "x.tmp", "");
        touch(root, ".hidden.pdf", "");
        touch(root, "desktop.ini", "");
        touch(root, "~$draft.docx", "");
        let own = touch(root, "config.toml", "");

        let opts = Options {
            dry_run: false,
            exclude: vec![own],
        };
        let r = organize(root, &Config::default(), &opts).unwrap();
        assert!(r.moved.is_empty(), "{:?}", r.moved);
        let reasons: std::collections::HashMap<_, _> = r
            .skipped
            .iter()
            .map(|(p, why)| (p.file_name().unwrap().to_str().unwrap().to_owned(), *why))
            .collect();
        assert_eq!(reasons["big.iso.crdownload"], SkipReason::Incomplete);
        assert_eq!(reasons["video.mkv.part"], SkipReason::Incomplete);
        assert_eq!(reasons["video.mkv"], SkipReason::DownloadInProgress);
        assert_eq!(reasons["x.tmp"], SkipReason::Incomplete);
        assert_eq!(reasons[".hidden.pdf"], SkipReason::Hidden);
        assert_eq!(reasons["desktop.ini"], SkipReason::Ignored);
        assert_eq!(reasons["~$draft.docx"], SkipReason::Ignored);
        assert_eq!(reasons["config.toml"], SkipReason::Excluded);
        assert!(r.has_transient_skips());
        assert!(r.created_dirs.is_empty());
    }

    #[test]
    fn hidden_files_are_moved_when_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        touch(root, ".profile.txt", "");
        let config = Config {
            skip_hidden: false,
            ..Config::default()
        };
        let r = organize(root, &config, &Options::default()).unwrap();
        assert_eq!(r.moved.len(), 1);
        assert!(root.join("Documents").join(".profile.txt").exists());
    }

    #[test]
    fn a_file_blocking_a_category_folder_is_an_error_not_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        // A plain file called "Images" sits where the category folder should be.
        let blocker = touch(root, "Images", "i am a file");
        touch(root, "pic.png", "");
        let opts = Options {
            dry_run: false,
            exclude: vec![blocker.clone()],
        };
        let r = organize(root, &Config::default(), &opts).unwrap();
        assert_eq!(r.errors.len(), 1);
        assert!(r.moved.is_empty());
        assert!(root.join("pic.png").exists());
        assert_eq!(fs::read_to_string(blocker).unwrap(), "i am a file");
    }

    #[test]
    fn organize_then_undo_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Downloads");
        fs::create_dir(&root).unwrap();
        let log = dir.path().join("history.json");
        touch(&root, "a.pdf", "a");
        touch(&root, "b.png", "b");

        let r = run(&root, false);
        crate::history::record_batch(&log, r.to_batch(&root).unwrap()).unwrap();
        assert!(!root.join("a.pdf").exists());

        // Dry-run undo changes nothing.
        let preview = crate::history::undo_last(&log, true).unwrap();
        assert_eq!(preview.restored.len(), 2);
        assert!(root.join("Documents").join("a.pdf").exists());

        let u = crate::history::undo_last(&log, false).unwrap();
        assert_eq!(u.restored.len(), 2);
        assert!(u.errors.is_empty());
        assert_eq!(fs::read_to_string(root.join("a.pdf")).unwrap(), "a");
        assert_eq!(fs::read_to_string(root.join("b.png")).unwrap(), "b");
        // The empty category folders we created are cleaned up.
        assert!(!root.join("Documents").exists());
        assert!(!root.join("Images").exists());
        assert_eq!(u.removed_dirs.len(), 2);
        // Nothing left to undo.
        assert!(crate::history::undo_last(&log, false)
            .unwrap()
            .batch_timestamp
            .is_none());
    }
}
