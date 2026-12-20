//! End-to-end tests that run the real executable.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Sandbox {
    _dir: tempfile::TempDir,
    root: PathBuf,
    config: PathBuf,
    history: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Downloads");
        fs::create_dir(&root).unwrap();
        Self {
            config: dir.path().join("cfg").join("config.toml"),
            history: dir.path().join("state").join("history.json"),
            root,
            _dir: dir,
        }
    }

    fn file(&self, name: &str, body: &str) -> PathBuf {
        let p = self.root.join(name);
        fs::write(&p, body).unwrap();
        p
    }

    fn run(&self, extra: &[&str], with_path: bool) -> Output {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_auto-file-organizer"));
        cmd.arg("--no-color")
            .arg("--config")
            .arg(&self.config)
            .arg("--history")
            .arg(&self.history)
            .args(extra);
        if with_path {
            cmd.arg(&self.root);
        }
        cmd.output().unwrap()
    }
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn exists(root: &Path, rel: &[&str]) -> bool {
    rel.iter()
        .fold(root.to_path_buf(), |p, c| p.join(c))
        .exists()
}

#[test]
fn dry_run_sort_and_undo_end_to_end() {
    let s = Sandbox::new();
    s.file("holiday.png", "img");
    s.file("invoice.pdf", "pdf");
    s.file("big.zip.crdownload", "partial");

    // 1. Dry run: plans moves, touches nothing, but creates the default config.
    let out = s.run(&["--dry-run"], true);
    assert!(out.status.success(), "{out:?}");
    let text = stdout(&out);
    assert!(text.contains("DRY RUN"), "{text}");
    assert!(text.contains("Would move 2 files"), "{text}");
    assert!(s.config.exists(), "default config should be generated");
    assert!(s.root.join("holiday.png").exists());
    assert!(!s.root.join("Images").exists());
    assert!(!s.history.exists());

    // 2. Real run.
    let out = s.run(&[], true);
    assert!(out.status.success(), "{out:?}");
    assert!(stdout(&out).contains("Moved 2 files"));
    assert!(exists(&s.root, &["Images", "holiday.png"]));
    assert!(exists(&s.root, &["Documents", "invoice.pdf"]));
    assert!(s.root.join("big.zip.crdownload").exists());
    assert!(s.history.exists());

    // 3. Undo.
    let out = s.run(&["--undo"], false);
    assert!(out.status.success(), "{out:?}");
    assert!(
        stdout(&out).contains("Restored 2 files"),
        "{}",
        stdout(&out)
    );
    assert_eq!(
        fs::read_to_string(s.root.join("holiday.png")).unwrap(),
        "img"
    );
    assert_eq!(
        fs::read_to_string(s.root.join("invoice.pdf")).unwrap(),
        "pdf"
    );
    assert!(!s.root.join("Images").exists());

    // 4. Nothing left to undo.
    let out = s.run(&["--undo"], false);
    assert!(out.status.success());
    assert!(stdout(&out).contains("Nothing to undo"));
}

#[test]
fn duplicates_are_renamed_never_overwritten() {
    let s = Sandbox::new();
    fs::create_dir(s.root.join("Documents")).unwrap();
    fs::write(s.root.join("Documents").join("cv.pdf"), "old cv").unwrap();
    s.file("cv.pdf", "new cv");

    let out = s.run(&[], true);
    assert!(out.status.success(), "{out:?}");
    assert!(stdout(&out).contains("renamed"));
    let docs = s.root.join("Documents");
    assert_eq!(fs::read_to_string(docs.join("cv.pdf")).unwrap(), "old cv");
    assert_eq!(
        fs::read_to_string(docs.join("cv (1).pdf")).unwrap(),
        "new cv"
    );
}

#[test]
fn custom_config_rules_are_used() {
    let s = Sandbox::new();
    fs::create_dir_all(s.config.parent().unwrap()).unwrap();
    fs::write(
        &s.config,
        "other_folder = \"Misc\"\n[[categories]]\nname = \"Ebooks\"\nextensions = [\"epub\"]\n",
    )
    .unwrap();
    s.file("novel.epub", "");
    s.file("photo.jpg", "");

    let out = s.run(&[], true);
    assert!(out.status.success(), "{out:?}");
    assert!(exists(&s.root, &["Ebooks", "novel.epub"]));
    assert!(exists(&s.root, &["Misc", "photo.jpg"]));
}

#[test]
fn bad_input_fails_cleanly() {
    let s = Sandbox::new();
    let missing = s.root.join("does-not-exist");
    let out = s.run(&[missing.to_str().unwrap()], false);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("does not exist"));

    fs::create_dir_all(s.config.parent().unwrap()).unwrap();
    fs::write(&s.config, "categories = 5").unwrap();
    let out = s.run(&[], true);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("invalid configuration"));

    let out = s.run(&["--undo", "--watch"], false);
    assert!(!out.status.success());
}
