//! Sorting rules, loaded from `config.toml`.

use std::collections::HashSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, IoContext, Result};

/// The commented template written to disk when no config file exists.
pub const DEFAULT_CONFIG_TOML: &str = include_str!("../assets/default_config.toml");

/// Complete organizer configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Folder used for files that match no category.
    pub other_folder: String,
    /// Skip files with the hidden/system attribute or a leading dot.
    pub skip_hidden: bool,
    /// Extensions of unfinished downloads (without the dot, lowercase).
    pub ignore_extensions: Vec<String>,
    /// Exact file names that are never moved (lowercase).
    pub ignore_files: Vec<String>,
    /// File-name prefixes that are never moved (lowercase).
    pub ignore_prefixes: Vec<String>,
    /// Timing for `--watch` mode.
    pub watch: WatchConfig,
    /// Category folders, in priority order.
    pub categories: Vec<Category>,
}

/// Timing parameters for watch mode, in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WatchConfig {
    pub settle_ms: u64,
    pub max_wait_ms: u64,
    pub retry_ms: u64,
}

/// One destination folder and the extensions that belong in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Category {
    pub name: String,
    pub extensions: Vec<String>,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            settle_ms: 2_000,
            max_wait_ms: 30_000,
            retry_ms: 5_000,
        }
    }
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn category(name: &str, extensions: &[&str]) -> Category {
    Category {
        name: name.to_owned(),
        extensions: strings(extensions),
    }
}

impl Default for Config {
    /// Built-in defaults. Kept in sync with `assets/default_config.toml`
    /// (enforced by a unit test).
    fn default() -> Self {
        Self {
            other_folder: "Other".to_owned(),
            skip_hidden: true,
            ignore_extensions: strings(&[
                "crdownload",
                "part",
                "partial",
                "tmp",
                "temp",
                "download",
                "opdownload",
                "!ut",
                "aria2",
            ]),
            ignore_files: strings(&["desktop.ini", "thumbs.db"]),
            ignore_prefixes: strings(&["~$"]),
            watch: WatchConfig::default(),
            categories: vec![
                category(
                    "Images",
                    &[
                        "jpg", "jpeg", "jfif", "png", "gif", "bmp", "tif", "tiff", "webp", "avif",
                        "heic", "heif", "svg", "ico", "psd", "raw", "cr2", "nef", "arw", "dng",
                    ],
                ),
                category(
                    "Documents",
                    &[
                        "pdf", "doc", "docx", "odt", "rtf", "txt", "md", "xls", "xlsx", "ods",
                        "csv", "ppt", "pptx", "odp", "epub", "mobi", "djvu", "xps", "one", "tex",
                    ],
                ),
                category(
                    "Videos",
                    &[
                        "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "mpg", "mpeg",
                        "3gp", "vob", "m2ts",
                    ],
                ),
                category(
                    "Audio",
                    &[
                        "mp3", "wav", "flac", "aac", "ogg", "oga", "opus", "wma", "m4a", "aiff",
                        "alac", "mid", "midi",
                    ],
                ),
                category(
                    "Archives",
                    &[
                        "zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "xz", "zst", "cab", "iso",
                        "img", "tar.gz", "tar.bz2", "tar.xz", "tar.zst",
                    ],
                ),
                category(
                    "Installers",
                    &[
                        "exe",
                        "msi",
                        "msix",
                        "msixbundle",
                        "appx",
                        "appxbundle",
                        "apk",
                        "dmg",
                        "pkg",
                        "deb",
                        "rpm",
                        "appimage",
                    ],
                ),
                category(
                    "Code",
                    &[
                        "rs", "py", "js", "mjs", "ts", "jsx", "tsx", "java", "kt", "c", "h", "cpp",
                        "hpp", "cs", "go", "rb", "php", "swift", "lua", "r", "sql", "sh", "ps1",
                        "bat", "cmd", "html", "htm", "css", "scss", "json", "xml", "yaml", "yml",
                        "toml", "ini", "ipynb",
                    ],
                ),
            ],
        }
    }
}

impl Config {
    /// Parses and validates a TOML document.
    pub fn from_toml_str(text: &str) -> Result<Self> {
        let mut config: Config = toml::from_str(text).map_err(|e| Error::Config(e.to_string()))?;
        config.normalize_and_validate()?;
        Ok(config)
    }

    /// Loads the config at `path`, writing the default template first if the
    /// file does not exist. Returns the config and whether it was just created.
    pub fn load_or_create(path: &Path) -> Result<(Self, bool)> {
        if !path.exists() {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)
                        .context(|| format!("cannot create config folder {}", parent.display()))?;
                }
            }
            fs::write(path, DEFAULT_CONFIG_TOML)
                .context(|| format!("cannot write default config {}", path.display()))?;
            return Ok((Self::from_toml_str(DEFAULT_CONFIG_TOML)?, true));
        }
        let text = fs::read_to_string(path)
            .context(|| format!("cannot read config {}", path.display()))?;
        let config = Self::from_toml_str(&text)
            .map_err(|e| Error::Config(format!("{}: {}", path.display(), strip_prefix(&e))))?;
        Ok((config, false))
    }

    /// Lower-cases names/extensions, strips leading dots and rejects values
    /// that cannot be used as Windows folder names.
    pub fn normalize_and_validate(&mut self) -> Result<()> {
        self.other_folder = self.other_folder.trim().to_owned();
        validate_folder_name(&self.other_folder)
            .map_err(|e| Error::Config(format!("other_folder: {e}")))?;

        self.ignore_extensions =
            normalize_extensions(&self.ignore_extensions, "ignore_extensions")?;
        self.ignore_files = normalize_list(&self.ignore_files);
        self.ignore_prefixes = normalize_list(&self.ignore_prefixes);

        if self.watch.settle_ms == 0 {
            return Err(Error::Config(
                "watch.settle_ms must be greater than 0".into(),
            ));
        }
        if self.watch.retry_ms == 0 {
            return Err(Error::Config(
                "watch.retry_ms must be greater than 0".into(),
            ));
        }
        self.watch.max_wait_ms = self.watch.max_wait_ms.max(self.watch.settle_ms);

        let mut seen = HashSet::new();
        seen.insert(self.other_folder.to_lowercase());
        for cat in &mut self.categories {
            cat.name = cat.name.trim().to_owned();
            validate_folder_name(&cat.name)
                .map_err(|e| Error::Config(format!("category \"{}\": {e}", cat.name)))?;
            if !seen.insert(cat.name.to_lowercase()) {
                return Err(Error::Config(format!(
                    "category \"{}\" is defined more than once (or equals other_folder)",
                    cat.name
                )));
            }
            cat.extensions =
                normalize_extensions(&cat.extensions, &format!("category \"{}\"", cat.name))?;
        }
        Ok(())
    }

    /// Returns the destination folder name for a file name.
    ///
    /// The longest matching extension wins (so a custom `tar.gz` rule beats a
    /// generic `gz` rule); ties are resolved by category order.
    pub fn category_for(&self, file_name: &str) -> &str {
        let lower = file_name.to_lowercase();
        let mut best: Option<(&str, usize)> = None;
        for cat in &self.categories {
            for ext in &cat.extensions {
                if has_extension(&lower, ext) && best.is_none_or(|(_, len)| ext.len() > len) {
                    best = Some((&cat.name, ext.len()));
                }
            }
        }
        best.map_or(self.other_folder.as_str(), |(name, _)| name)
    }

    /// True if the (lowercase) file name ends in an unfinished-download extension.
    pub fn is_incomplete(&self, lower_name: &str) -> bool {
        self.ignore_extensions
            .iter()
            .any(|ext| has_extension(lower_name, ext))
    }

    /// True if the (lowercase) file name is explicitly ignored.
    pub fn is_ignored_name(&self, lower_name: &str) -> bool {
        self.ignore_files.iter().any(|f| f == lower_name)
            || self
                .ignore_prefixes
                .iter()
                .any(|p| lower_name.starts_with(p.as_str()))
    }
}

/// `name` ends with `.ext` and has at least one character before that dot.
fn has_extension(lower_name: &str, ext: &str) -> bool {
    lower_name.len() > ext.len() + 1
        && lower_name.ends_with(ext)
        && lower_name[..lower_name.len() - ext.len()].ends_with('.')
}

fn strip_prefix(e: &Error) -> String {
    match e {
        Error::Config(msg) => msg.clone(),
        other => other.to_string(),
    }
}

fn normalize_list(items: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    items
        .iter()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty() && seen.insert(s.clone()))
        .collect()
}

fn normalize_extensions(items: &[String], what: &str) -> Result<Vec<String>> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for raw in items {
        let ext = raw.trim().trim_start_matches('.').to_lowercase();
        if ext.is_empty() {
            return Err(Error::Config(format!("{what}: empty extension")));
        }
        if ext.contains(['/', '\\', ' ']) || ext.ends_with('.') || ext.contains("..") {
            return Err(Error::Config(format!(
                "{what}: invalid extension \"{raw}\""
            )));
        }
        if seen.insert(ext.clone()) {
            out.push(ext);
        }
    }
    Ok(out)
}

/// Checks that `name` is a single, valid Windows folder name.
pub fn validate_folder_name(name: &str) -> std::result::Result<(), String> {
    if name.is_empty() {
        return Err("folder name is empty".into());
    }
    if name == "." || name == ".." {
        return Err("folder name cannot be \".\" or \"..\"".into());
    }
    if let Some(c) = name.chars().find(|c| {
        matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control()
    }) {
        return Err(format!("folder name contains invalid character {c:?}"));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err("folder name cannot end with a dot or space".into());
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit()
            && stem.as_bytes()[3] != b'0');
    if reserved {
        return Err(format!("\"{name}\" is a reserved Windows device name"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_matches_builtin_default() {
        let parsed = Config::from_toml_str(DEFAULT_CONFIG_TOML).unwrap();
        assert_eq!(parsed, Config::default());
    }

    #[test]
    fn default_categories_are_complete() {
        let c = Config::default();
        let names: Vec<_> = c.categories.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Images",
                "Documents",
                "Videos",
                "Audio",
                "Archives",
                "Installers",
                "Code"
            ]
        );
        assert_eq!(c.other_folder, "Other");
    }

    #[test]
    fn sorts_by_extension_case_insensitively() {
        let c = Config::default();
        assert_eq!(c.category_for("Photo.JPG"), "Images");
        assert_eq!(c.category_for("report.pdf"), "Documents");
        assert_eq!(c.category_for("clip.mkv"), "Videos");
        assert_eq!(c.category_for("song.Mp3"), "Audio");
        assert_eq!(c.category_for("backup.tar.gz"), "Archives");
        assert_eq!(c.category_for("setup.exe"), "Installers");
        assert_eq!(c.category_for("main.rs"), "Code");
        assert_eq!(c.category_for("README"), "Other");
        assert_eq!(c.category_for("weird.xyz123"), "Other");
        // A bare dot-name is not an extension match.
        assert_eq!(c.category_for(".zip"), "Other");
    }

    #[test]
    fn longest_extension_wins() {
        let c = Config::from_toml_str(
            r#"
            [[categories]]
            name = "Archives"
            extensions = ["gz"]

            [[categories]]
            name = "Backups"
            extensions = ["tar.gz"]
            "#,
        )
        .unwrap();
        assert_eq!(c.category_for("site.tar.gz"), "Backups");
        assert_eq!(c.category_for("log.gz"), "Archives");
    }

    #[test]
    fn custom_rules_replace_defaults_and_are_normalized() {
        let c = Config::from_toml_str(
            r#"
            other_folder = "Misc"
            [[categories]]
            name = "  Books "
            extensions = [".EPUB", "pdf", "pdf"]
            "#,
        )
        .unwrap();
        assert_eq!(c.categories.len(), 1);
        assert_eq!(c.categories[0].name, "Books");
        assert_eq!(c.categories[0].extensions, ["epub", "pdf"]);
        assert_eq!(c.category_for("novel.epub"), "Books");
        assert_eq!(c.category_for("photo.jpg"), "Misc");
        // Unspecified sections keep their defaults.
        assert_eq!(c.watch, WatchConfig::default());
        assert!(c.is_incomplete("x.crdownload"));
    }

    #[test]
    fn rejects_invalid_configs() {
        for bad in [
            "other_folder = \"a/b\"",
            "other_folder = \"CON\"",
            "[[categories]]\nname = \"\"\nextensions = [\"a\"]",
            "[[categories]]\nname = \"X\"\nextensions = [\"\"]",
            "[[categories]]\nname = \"X\"\nextensions = [\"a\"]\n[[categories]]\nname = \"x\"\nextensions = [\"b\"]",
            "[[categories]]\nname = \"Other\"\nextensions = [\"a\"]",
            "unknown_key = 1",
            "[watch]\nsettle_ms = 0",
        ] {
            assert!(Config::from_toml_str(bad).is_err(), "should reject: {bad}");
        }
    }

    #[test]
    fn folder_name_validation() {
        assert!(validate_folder_name("Images").is_ok());
        assert!(validate_folder_name("COM10").is_ok());
        assert!(validate_folder_name("lpt1").is_err());
        assert!(validate_folder_name("trailing.").is_err());
        assert!(validate_folder_name("a?b").is_err());
    }

    #[test]
    fn incomplete_and_ignored_names() {
        let c = Config::default();
        assert!(c.is_incomplete("movie.mp4.crdownload"));
        assert!(c.is_incomplete("file.part"));
        assert!(c.is_incomplete("abc.tmp"));
        assert!(!c.is_incomplete("partial.pdf"));
        assert!(c.is_ignored_name("desktop.ini"));
        assert!(c.is_ignored_name("~$report.docx"));
        assert!(!c.is_ignored_name("report.docx"));
    }

    #[test]
    fn load_or_create_writes_default_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("config.toml");
        let (config, created) = Config::load_or_create(&path).unwrap();
        assert!(created);
        assert!(path.exists());
        assert_eq!(config, Config::default());

        fs::write(&path, "other_folder = \"Stuff\"").unwrap();
        let (config, created) = Config::load_or_create(&path).unwrap();
        assert!(!created);
        assert_eq!(config.other_folder, "Stuff");
    }
}
