//! JSON log of moved files, used by `--undo`.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{Error, IoContext, Result};
use crate::fsops::{move_no_clobber, path_exists, path_key, unique_destination};

/// Oldest batches are dropped once the log holds this many.
pub const MAX_BATCHES: usize = 100;
const FORMAT_VERSION: u32 = 1;

/// One file move: where it was and where it went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoveRecord {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// All moves made by a single organize run (or one watch-mode pass).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Batch {
    /// Seconds since the Unix epoch (UTC).
    pub timestamp: u64,
    /// The folder that was organized.
    pub root: PathBuf,
    pub moves: Vec<MoveRecord>,
    /// Category folders created by this batch; removed on undo if empty.
    #[serde(default)]
    pub created_dirs: Vec<PathBuf>,
}

impl Batch {
    pub fn new(root: PathBuf, moves: Vec<MoveRecord>, created_dirs: Vec<PathBuf>) -> Self {
        Self {
            timestamp: now_unix(),
            root,
            moves,
            created_dirs,
        }
    }
}

/// The whole history file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    pub version: u32,
    pub batches: Vec<Batch>,
}

impl Default for History {
    fn default() -> Self {
        Self {
            version: FORMAT_VERSION,
            batches: Vec::new(),
        }
    }
}

impl History {
    /// Loads the log; a missing file is an empty history. A corrupt file is an
    /// error (it is never silently overwritten).
    pub fn load(path: &Path) -> Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => {
                return Err(Error::Io {
                    context: format!("cannot read history {}", path.display()),
                    source: e,
                })
            }
        };
        if text.trim().is_empty() {
            return Ok(Self::default());
        }
        serde_json::from_str(&text).map_err(|e| {
            Error::History(format!(
                "{} is corrupt ({e}); fix or delete it to continue",
                path.display()
            ))
        })
    }

    /// Saves atomically (write to a temp file, then rename over the original).
    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            fs::create_dir_all(parent)
                .context(|| format!("cannot create history folder {}", parent.display()))?;
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| Error::History(format!("cannot serialize history: {e}")))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, json).context(|| format!("cannot write {}", tmp.display()))?;
        fs::rename(&tmp, path).context(|| format!("cannot replace {}", path.display()))
    }

    /// Appends a batch, keeping at most [`MAX_BATCHES`].
    pub fn push(&mut self, batch: Batch) {
        self.batches.push(batch);
        if self.batches.len() > MAX_BATCHES {
            let excess = self.batches.len() - MAX_BATCHES;
            self.batches.drain(..excess);
        }
    }
}

/// Loads the log at `path`, appends `batch` and saves it again.
pub fn record_batch(path: &Path, batch: Batch) -> Result<()> {
    let mut history = History::load(path)?;
    history.push(batch);
    history.save(path)
}

/// One file put back by `--undo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    /// Where the file was (inside a category folder).
    pub from: PathBuf,
    /// Where it was restored to.
    pub to: PathBuf,
    /// The location recorded in the history (its original path).
    pub original: PathBuf,
}

impl Restored {
    /// True if the original name was taken, so the file got a `(n)` suffix.
    pub fn renamed(&self) -> bool {
        self.to != self.original
    }
}

/// What `--undo` did (or would do, in dry-run mode).
#[derive(Debug, Default)]
pub struct UndoReport {
    pub dry_run: bool,
    /// Timestamp of the batch being undone; `None` if history was empty.
    pub batch_timestamp: Option<u64>,
    pub restored: Vec<Restored>,
    /// Files that were no longer where we left them.
    pub missing: Vec<PathBuf>,
    /// Files that could not be moved back (kept in history for a retry).
    pub errors: Vec<(PathBuf, String)>,
    /// Empty category folders that were removed.
    pub removed_dirs: Vec<PathBuf>,
}

/// Restores the most recent batch in the history log.
///
/// Files are moved back to their original names; if that name has been taken
/// in the meantime, the file is restored as `name (1).ext` instead, so nothing
/// is overwritten. Moves that fail are written back to the history so a later
/// `--undo` can retry them.
pub fn undo_last(history_path: &Path, dry_run: bool) -> Result<UndoReport> {
    let mut history = History::load(history_path)?;
    let mut report = UndoReport {
        dry_run,
        ..UndoReport::default()
    };
    let Some(batch) = history.batches.pop() else {
        return Ok(report);
    };
    report.batch_timestamp = Some(batch.timestamp);

    let mut reserved: HashSet<String> = HashSet::new();
    let mut failed: Vec<MoveRecord> = Vec::new();

    for rec in batch.moves.iter().rev() {
        if !path_exists(&rec.to) {
            report.missing.push(rec.to.clone());
            continue;
        }
        let (Some(parent), Some(name)) = (
            rec.from.parent(),
            rec.from.file_name().and_then(|n| n.to_str()),
        ) else {
            report
                .errors
                .push((rec.to.clone(), "invalid original path in history".into()));
            continue;
        };
        let target = unique_destination(parent, name, |p| {
            reserved.contains(&path_key(p)) || path_exists(p)
        });
        if dry_run {
            reserved.insert(path_key(&target));
            report.restored.push(Restored {
                from: rec.to.clone(),
                to: target,
                original: rec.from.clone(),
            });
            continue;
        }
        if let Err(e) = fs::create_dir_all(parent) {
            report.errors.push((rec.to.clone(), e.to_string()));
            failed.push(rec.clone());
            continue;
        }
        match move_no_clobber(&rec.to, &target) {
            Ok(()) => report.restored.push(Restored {
                from: rec.to.clone(),
                to: target,
                original: rec.from.clone(),
            }),
            Err(e) => {
                report.errors.push((rec.to.clone(), e.to_string()));
                failed.push(rec.clone());
            }
        }
    }

    if dry_run {
        return Ok(report);
    }

    // Remove category folders this batch created, if they are now empty.
    for dir in batch.created_dirs.iter().rev() {
        if fs::remove_dir(dir).is_ok() {
            report.removed_dirs.push(dir.clone());
        }
    }

    if !failed.is_empty() {
        failed.reverse();
        history.batches.push(Batch {
            moves: failed,
            ..batch
        });
    }
    history.save(history_path)?;
    Ok(report)
}

/// Current time as seconds since the Unix epoch.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Downloads");
        fs::create_dir_all(root.join("Documents")).unwrap();
        let log = dir.path().join("state").join("history.json");
        (dir, root, log)
    }

    #[test]
    fn missing_or_empty_history_is_empty() {
        let (_d, _root, log) = setup();
        assert!(History::load(&log).unwrap().batches.is_empty());
        let r = undo_last(&log, false).unwrap();
        assert!(r.batch_timestamp.is_none());
    }

    #[test]
    fn corrupt_history_is_an_error_and_is_kept() {
        let (_d, _root, log) = setup();
        fs::create_dir_all(log.parent().unwrap()).unwrap();
        fs::write(&log, "{not json").unwrap();
        assert!(matches!(History::load(&log), Err(Error::History(_))));
        assert!(undo_last(&log, false).is_err());
        assert_eq!(fs::read_to_string(&log).unwrap(), "{not json");
    }

    #[test]
    fn push_caps_batches() {
        let mut h = History::default();
        for i in 0..(MAX_BATCHES + 5) {
            let mut b = Batch::new(PathBuf::from("r"), vec![], vec![]);
            b.timestamp = i as u64;
            h.push(b);
        }
        assert_eq!(h.batches.len(), MAX_BATCHES);
        assert_eq!(h.batches[0].timestamp, 5);
    }

    #[test]
    fn undo_restores_last_batch_only() {
        let (_d, root, log) = setup();
        let docs = root.join("Documents");
        fs::write(docs.join("old.pdf"), "old").unwrap();
        fs::write(docs.join("new.pdf"), "new").unwrap();
        record_batch(
            &log,
            Batch::new(
                root.clone(),
                vec![MoveRecord {
                    from: root.join("old.pdf"),
                    to: docs.join("old.pdf"),
                }],
                vec![],
            ),
        )
        .unwrap();
        record_batch(
            &log,
            Batch::new(
                root.clone(),
                vec![MoveRecord {
                    from: root.join("new.pdf"),
                    to: docs.join("new.pdf"),
                }],
                vec![],
            ),
        )
        .unwrap();

        let r = undo_last(&log, false).unwrap();
        assert_eq!(r.restored.len(), 1);
        assert_eq!(fs::read_to_string(root.join("new.pdf")).unwrap(), "new");
        assert!(docs.join("old.pdf").exists());
        assert_eq!(History::load(&log).unwrap().batches.len(), 1);
    }

    #[test]
    fn undo_never_overwrites_a_reused_name() {
        let (_d, root, log) = setup();
        let docs = root.join("Documents");
        fs::write(docs.join("a.pdf"), "moved").unwrap();
        fs::write(root.join("a.pdf"), "newer download").unwrap();
        record_batch(
            &log,
            Batch::new(
                root.clone(),
                vec![MoveRecord {
                    from: root.join("a.pdf"),
                    to: docs.join("a.pdf"),
                }],
                vec![],
            ),
        )
        .unwrap();

        let r = undo_last(&log, false).unwrap();
        assert_eq!(r.restored[0].to, root.join("a (1).pdf"));
        assert!(r.restored[0].renamed());
        assert_eq!(
            fs::read_to_string(root.join("a.pdf")).unwrap(),
            "newer download"
        );
        assert_eq!(fs::read_to_string(root.join("a (1).pdf")).unwrap(), "moved");
    }

    #[test]
    fn undo_reports_missing_files() {
        let (_d, root, log) = setup();
        record_batch(
            &log,
            Batch::new(
                root.clone(),
                vec![MoveRecord {
                    from: root.join("gone.pdf"),
                    to: root.join("Documents").join("gone.pdf"),
                }],
                vec![],
            ),
        )
        .unwrap();
        let r = undo_last(&log, false).unwrap();
        assert_eq!(r.missing.len(), 1);
        assert!(r.restored.is_empty());
        assert!(History::load(&log).unwrap().batches.is_empty());
    }
}
