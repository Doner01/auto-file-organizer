//! `--watch`: sort new files as soon as their downloads finish.
//!
//! Strategy: listen for file-system events in the target folder (not its
//! sub-folders), wait until the folder has been quiet for `settle_ms`, then
//! run a normal organize pass. Unfinished downloads are skipped by the pass
//! itself; when a browser renames `file.pdf.crdownload` to `file.pdf` that
//! rename is a new event, which triggers the next pass. Files that were
//! skipped because they were busy are retried every `retry_ms`.

use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use notify::event::{ModifyKind, RenameMode};
use notify::{Event, EventKind, RecursiveMode, Watcher};

use crate::config::Config;
use crate::error::{Error, Result};
use crate::logger::Logger;

/// How often the loop wakes up to check timers and the stop flag.
const TICK: Duration = Duration::from_millis(200);

/// Runs until `should_stop` returns true (or forever in normal use).
///
/// `run_pass` performs one organize pass and returns `true` if some files
/// were busy and should be retried later. It is called once immediately to
/// sort files that are already present.
pub fn watch_loop<P, S>(
    root: &Path,
    config: &Config,
    logger: &Logger,
    mut run_pass: P,
    should_stop: S,
) -> Result<()>
where
    P: FnMut() -> bool,
    S: Fn() -> bool,
{
    let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
    let mut watcher = notify::recommended_watcher(tx)
        .map_err(|e| Error::Watch(format!("cannot start file watcher: {e}")))?;
    watcher
        .watch(root, RecursiveMode::NonRecursive)
        .map_err(|e| Error::Watch(format!("cannot watch {}: {e}", root.display())))?;

    let settle = Duration::from_millis(config.watch.settle_ms);
    let max_wait = Duration::from_millis(config.watch.max_wait_ms);
    let retry = Duration::from_millis(config.watch.retry_ms);

    let mut retry_at = run_pass().then(|| Instant::now() + retry);
    let mut first_event: Option<Instant> = None;
    let mut last_event: Option<Instant> = None;

    while !should_stop() {
        match rx.recv_timeout(TICK) {
            Ok(Ok(event)) => {
                if is_relevant(&event, root, config) {
                    let now = Instant::now();
                    first_event.get_or_insert(now);
                    last_event = Some(now);
                }
            }
            Ok(Err(e)) => logger.warn(format!("file watcher reported an error: {e}")),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Error::Watch("file watcher stopped unexpectedly".into()));
            }
        }

        let now = Instant::now();
        let events_due = match (first_event, last_event) {
            (Some(first), Some(last)) => now >= last + settle || now >= first + max_wait,
            _ => false,
        };
        let retry_due = retry_at.is_some_and(|t| now >= t);
        if events_due || retry_due {
            first_event = None;
            last_event = None;
            retry_at = run_pass().then(|| Instant::now() + retry);
        }
    }
    Ok(())
}

/// Should this event trigger a sort pass?
fn is_relevant(event: &Event, root: &Path, config: &Config) -> bool {
    match event.kind {
        // Reads, deletions and "renamed away" never bring in new files.
        EventKind::Access(_) | EventKind::Remove(_) => return false,
        EventKind::Modify(ModifyKind::Name(RenameMode::From)) => return false,
        _ => {}
    }
    if event.paths.is_empty() || event.need_rescan() {
        return true;
    }
    event.paths.iter().any(|p| {
        let in_root = p.parent().is_some_and(|parent| parent == root);
        let still_downloading = p
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| config.is_incomplete(&n.to_lowercase()));
        in_root && !still_downloading
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::organizer::{organize, Options};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    use std::thread;

    fn event(kind: EventKind, path: PathBuf) -> Event {
        Event::new(kind).add_path(path)
    }

    #[test]
    fn relevance_filter() {
        let root = Path::new("/dl");
        let c = Config::default();
        use notify::event::{CreateKind, RemoveKind};
        assert!(is_relevant(
            &event(EventKind::Create(CreateKind::File), root.join("a.pdf")),
            root,
            &c
        ));
        assert!(!is_relevant(
            &event(
                EventKind::Create(CreateKind::File),
                root.join("a.pdf.crdownload")
            ),
            root,
            &c
        ));
        assert!(!is_relevant(
            &event(EventKind::Remove(RemoveKind::File), root.join("a.pdf")),
            root,
            &c
        ));
        assert!(!is_relevant(
            &event(
                EventKind::Create(CreateKind::File),
                root.join("Images").join("a.png")
            ),
            root,
            &c
        ));
        assert!(is_relevant(
            &event(
                EventKind::Modify(ModifyKind::Name(RenameMode::To)),
                root.join("a.pdf")
            ),
            root,
            &c
        ));
    }

    #[test]
    fn watch_sorts_new_files_and_waits_for_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        fs::write(root.join("early.txt"), "already here").unwrap();

        let mut config = Config::default();
        config.watch.settle_ms = 150;
        config.watch.retry_ms = 150;
        let stop = Arc::new(AtomicBool::new(false));

        let handle = {
            let (root, config, stop) = (root.clone(), config.clone(), stop.clone());
            thread::spawn(move || {
                let logger = Logger::new(true, false, None).unwrap();
                watch_loop(
                    &root,
                    &config,
                    &logger,
                    || {
                        organize(&root, &config, &Options::default())
                            .unwrap()
                            .has_transient_skips()
                    },
                    || stop.load(Ordering::SeqCst),
                )
            })
        };

        let wait_for = |p: &Path| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !p.exists() {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {}",
                    p.display()
                );
                thread::sleep(Duration::from_millis(50));
            }
        };

        // Existing files are sorted on start-up.
        wait_for(&root.join("Documents").join("early.txt"));

        // A download in progress is left alone…
        let partial = root.join("movie.mp4.crdownload");
        fs::write(&partial, "data").unwrap();
        thread::sleep(Duration::from_millis(600));
        assert!(partial.exists());

        // …and sorted once the browser renames it to its final name.
        fs::rename(&partial, root.join("movie.mp4")).unwrap();
        wait_for(&root.join("Videos").join("movie.mp4"));

        stop.store(true, Ordering::SeqCst);
        handle.join().unwrap().unwrap();
    }
}
