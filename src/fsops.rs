//! Low-level, platform-aware file helpers: safe moves, duplicate naming,
//! hidden-file and in-use detection.

use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};

/// True if anything (file, folder or dangling link) exists at `path`.
pub fn path_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// A string key for comparing paths. Windows file names are case-insensitive.
pub fn path_key(path: &Path) -> String {
    let s = path.to_string_lossy();
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.into_owned()
    }
}

/// Splits a file name into `(stem, extension)`, where the extension keeps its
/// leading dot. `.tar.*` double extensions are kept together and dot-files
/// such as `.env` have no extension.
///
/// ```
/// use auto_file_organizer::fsops::split_name;
/// assert_eq!(split_name("report.pdf"), ("report", ".pdf"));
/// assert_eq!(split_name("site.tar.gz"), ("site", ".tar.gz"));
/// assert_eq!(split_name("README"), ("README", ""));
/// ```
pub fn split_name(file_name: &str) -> (&str, &str) {
    let Some(dot) = file_name.rfind('.').filter(|&i| i > 0) else {
        return (file_name, "");
    };
    let stem = &file_name[..dot];
    if stem.len() > 4 && stem.to_ascii_lowercase().ends_with(".tar") {
        let split = stem.len() - 4;
        return (&file_name[..split], &file_name[split..]);
    }
    (stem, &file_name[dot..])
}

/// If `stem` ends with a Windows-style counter like `"file (3)"`, returns the
/// base (`"file"`) and the number.
pub fn strip_counter(stem: &str) -> (&str, Option<u64>) {
    if let Some(inner) = stem.strip_suffix(')') {
        if let Some(open) = inner.rfind(" (") {
            let digits = &inner[open + 2..];
            if !digits.is_empty() && open > 0 && digits.bytes().all(|b| b.is_ascii_digit()) {
                if let Ok(n) = digits.parse::<u64>() {
                    return (&inner[..open], Some(n));
                }
            }
        }
    }
    (stem, None)
}

/// Picks a destination in `dir` for `file_name` that is not taken.
///
/// Returns `dir/file_name` if free, otherwise `file (1).ext`, `file (2).ext`, …
/// A name that already carries a counter continues from it, like Explorer
/// does (`file (1).pdf` → `file (2).pdf`).
pub fn unique_destination<F>(dir: &Path, file_name: &str, mut is_taken: F) -> PathBuf
where
    F: FnMut(&Path) -> bool,
{
    let first = dir.join(file_name);
    if !is_taken(&first) {
        return first;
    }
    let (stem, ext) = split_name(file_name);
    let (base, start) = match strip_counter(stem) {
        (base, Some(n)) => (base, n.saturating_add(1)),
        (_, None) => (stem, 1),
    };
    (start..)
        .map(|n| dir.join(format!("{base} ({n}){ext}")))
        .find(|candidate| !is_taken(candidate))
        .expect("counter space exhausted")
}

/// Moves a file without ever replacing an existing file at `to`.
///
/// Fails with [`io::ErrorKind::AlreadyExists`] if `to` exists, so callers can
/// pick another name. Works across drives (falls back to copy + delete).
#[cfg(windows)]
pub fn move_no_clobber(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_COPY_ALLOWED};

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }
    let (src, dst) = (wide(from), wide(to));
    // SAFETY: both buffers are valid, NUL-terminated UTF-16 strings that
    // outlive the call. Without MOVEFILE_REPLACE_EXISTING the call fails with
    // ERROR_ALREADY_EXISTS instead of overwriting, atomically.
    let ok = unsafe { MoveFileExW(src.as_ptr(), dst.as_ptr(), MOVEFILE_COPY_ALLOWED) };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Moves a file without ever replacing an existing file at `to`.
///
/// Uses a hard link + unlink so the "does the target exist?" check is atomic.
#[cfg(not(windows))]
pub fn move_no_clobber(from: &Path, to: &Path) -> io::Result<()> {
    match fs::hard_link(from, to) {
        Ok(()) => fs::remove_file(from).inspect_err(|_| {
            let _ = fs::remove_file(to);
        }),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(e),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => copy_then_delete(from, to),
        Err(_) => {
            // File system without hard links: best-effort check, then rename.
            if path_exists(to) {
                return Err(io::Error::from(io::ErrorKind::AlreadyExists));
            }
            fs::rename(from, to)
        }
    }
}

#[cfg(not(windows))]
fn copy_then_delete(from: &Path, to: &Path) -> io::Result<()> {
    let mut src = fs::File::open(from)?;
    let mut dst = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)?;
    let copied = io::copy(&mut src, &mut dst).and_then(|_| dst.sync_all());
    if let Err(e) = copied {
        drop(dst);
        let _ = fs::remove_file(to);
        return Err(e);
    }
    if let Ok(perms) = src.metadata().map(|m| m.permissions()) {
        let _ = fs::set_permissions(to, perms);
    }
    fs::remove_file(from)
}

/// True for dot-files and, on Windows, files with the hidden or system attribute.
pub fn is_hidden(path: &Path, meta: &Metadata) -> bool {
    let dot = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with('.'));
    dot || has_hidden_attribute(meta)
}

#[cfg(windows)]
fn has_hidden_attribute(meta: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};
    meta.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
}

#[cfg(not(windows))]
fn has_hidden_attribute(_meta: &Metadata) -> bool {
    false
}

/// True if another process currently has the file open (Windows).
///
/// Opens the file with an exclusive share mode; Windows refuses with a
/// sharing/lock violation while a browser, installer or antivirus is still
/// using it. Other platforms have no mandatory locks, so this returns false.
#[cfg(windows)]
pub fn is_in_use(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    match fs::OpenOptions::new().read(true).share_mode(0).open(path) {
        Ok(_) => false,
        Err(e) => matches!(
            e.raw_os_error(),
            Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
        ),
    }
}

/// True if another process currently has the file open (Windows only).
#[cfg(not(windows))]
pub fn is_in_use(_path: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn split_name_cases() {
        assert_eq!(split_name("file.pdf"), ("file", ".pdf"));
        assert_eq!(split_name("my.file.v2.docx"), ("my.file.v2", ".docx"));
        assert_eq!(split_name("archive.TAR.GZ"), ("archive", ".TAR.GZ"));
        assert_eq!(split_name(".tar.gz"), (".tar", ".gz"));
        assert_eq!(split_name(".env"), (".env", ""));
        assert_eq!(split_name("Makefile"), ("Makefile", ""));
    }

    #[test]
    fn strip_counter_cases() {
        assert_eq!(strip_counter("file (3)"), ("file", Some(3)));
        assert_eq!(strip_counter("file (x)"), ("file (x)", None));
        assert_eq!(strip_counter("(1)"), ("(1)", None));
        assert_eq!(strip_counter("file(2)"), ("file(2)", None));
        assert_eq!(strip_counter("file ()"), ("file ()", None));
    }

    fn taken(names: &[&str]) -> impl FnMut(&Path) -> bool {
        let set: HashSet<String> = names.iter().map(|s| (*s).to_owned()).collect();
        move |p: &Path| set.contains(p.file_name().unwrap().to_str().unwrap())
    }

    #[test]
    fn unique_destination_renames_duplicates() {
        let d = Path::new("dir");
        assert_eq!(unique_destination(d, "a.pdf", taken(&[])), d.join("a.pdf"));
        assert_eq!(
            unique_destination(d, "a.pdf", taken(&["a.pdf"])),
            d.join("a (1).pdf")
        );
        assert_eq!(
            unique_destination(d, "a.pdf", taken(&["a.pdf", "a (1).pdf", "a (2).pdf"])),
            d.join("a (3).pdf")
        );
        assert_eq!(
            unique_destination(d, "a (1).pdf", taken(&["a (1).pdf"])),
            d.join("a (2).pdf")
        );
        assert_eq!(
            unique_destination(d, "site.tar.gz", taken(&["site.tar.gz"])),
            d.join("site (1).tar.gz")
        );
        assert_eq!(
            unique_destination(d, "LICENSE", taken(&["LICENSE"])),
            d.join("LICENSE (1)")
        );
    }

    #[test]
    fn move_no_clobber_moves_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.txt");
        let b = dir.path().join("b.txt");
        fs::write(&a, "A").unwrap();
        fs::write(&b, "B").unwrap();

        let err = move_no_clobber(&a, &b).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&a).unwrap(), "A");
        assert_eq!(fs::read_to_string(&b).unwrap(), "B");

        let c = dir.path().join("c.txt");
        move_no_clobber(&a, &c).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read_to_string(&c).unwrap(), "A");
    }

    #[test]
    fn dot_files_are_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join(".secret");
        fs::write(&p, "x").unwrap();
        assert!(is_hidden(&p, &fs::metadata(&p).unwrap()));
        let q = dir.path().join("visible.txt");
        fs::write(&q, "x").unwrap();
        assert!(!is_hidden(&q, &fs::metadata(&q).unwrap()));
    }

    #[cfg(windows)]
    #[test]
    fn hidden_attribute_is_detected() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("hidden.txt");
        fs::write(&p, "x").unwrap();
        let status = std::process::Command::new("attrib")
            .arg("+h")
            .arg(&p)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(is_hidden(&p, &fs::metadata(&p).unwrap()));
    }

    #[cfg(windows)]
    #[test]
    fn open_file_is_in_use() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("busy.bin");
        fs::write(&p, "x").unwrap();
        assert!(!is_in_use(&p));
        let _guard = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&p)
            .unwrap();
        assert!(is_in_use(&p));
    }
}
