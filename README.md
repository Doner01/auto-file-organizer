# Auto File Organizer

A fast, safe command-line tool for Windows that keeps your **Downloads** folder tidy.
It sorts files into category folders, can watch the folder and sort new downloads
as they finish, and can undo its last run.

```text
Downloads\
├── Images\       photo.jpg, screenshot.png …
├── Documents\    invoice.pdf, notes.docx …
├── Videos\       Audio\   Archives\   Installers\   Code\   Other\
└── movie.mp4.crdownload      ← still downloading, left alone
```

## Features

- **One command:** `auto-file-organizer` sorts your Downloads folder. Pass a path to sort any other folder.
- **`--dry-run`:** preview every move (including renames) without touching a single file.
- **`--watch`:** stay running and sort new downloads automatically once they finish.
- **`--undo`:** put the most recent batch of moved files back where they were.
- **Custom rules:** a `config.toml` file, created automatically on first run.
- **Safe by design**
  - Never overwrites anything. If the name is taken, the file becomes `file (1).pdf`, `file (2).pdf`, and so on. The move itself is atomic and refuses to replace existing files (Win32 `MoveFileExW` without `REPLACE_EXISTING`), so even a race with another program can't overwrite data.
  - Skips unfinished downloads (`.crdownload`, `.part`, `.tmp`, `.partial`, …), and also skips the finished-looking file when a companion like `movie.mp4.part` still exists, which is how Firefox works.
  - Skips hidden and system files, Office lock files (`~$…`), `desktop.ini` and `Thumbs.db`.
  - Skips files that are **in use** by another program (exclusive-open check on Windows). Watch mode retries them later.
  - Never touches sub-folders, symbolic links or junctions, or its own executable, config, log and history files.
  - One problem file never stops the run. Errors are reported for each file and the rest carry on.

## Install / build on Windows

### 1. Install Rust

Install Rust with [rustup](https://rustup.rs) (it also offers to install the required
*Visual Studio C++ Build Tools*), or use winget:

```powershell
winget install Rustlang.Rustup
winget install Microsoft.VisualStudio.2022.BuildTools --override "--quiet --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```

Open a **new** terminal afterwards and check `cargo --version`. Rust 1.85 or newer is required.

### 2. Build

```powershell
cd auto-file-organizer
cargo build --release
```

This produces two executables in `target\release\`:

| File | Use |
|---|---|
| `auto-file-organizer.exe` | Normal console program with coloured output. |
| `auto-file-organizer-silent.exe` | Same program, but no console window opens. For starting automatically at sign-in; output goes to a log file. |

Optionally copy them somewhere permanent (for example `C:\Tools\AutoFileOrganizer\`) and
add that folder to your `PATH`:

```powershell
New-Item -ItemType Directory -Force C:\Tools\AutoFileOrganizer | Out-Null
Copy-Item target\release\*.exe C:\Tools\AutoFileOrganizer\
Copy-Item scripts\*.ps1 C:\Tools\AutoFileOrganizer\
[Environment]::SetEnvironmentVariable('Path', $env:Path + ';C:\Tools\AutoFileOrganizer', 'User')
```

You can also install it into `%USERPROFILE%\.cargo\bin`, which is already on your PATH, with `cargo install --path .`.

### 3. Run the tests

```powershell
cargo test
cargo clippy --all-targets -- -D warnings
```

## Usage

```text
auto-file-organizer [OPTIONS] [PATH]
```

| Command | What it does |
|---|---|
| `auto-file-organizer` | Sort your Downloads folder once. |
| `auto-file-organizer --dry-run` | Show what would happen; change nothing. |
| `auto-file-organizer "D:\Inbox"` | Sort a different folder. |
| `auto-file-organizer --watch` | Sort now, then keep sorting new downloads (Ctrl+C to stop). |
| `auto-file-organizer --undo` | Move the files from the last run back. |
| `auto-file-organizer --undo --dry-run` | Preview the undo. |

All options:

| Option | Description |
|---|---|
| `-n`, `--dry-run` | Preview moves without touching files (works with `--watch` and `--undo` too). |
| `-w`, `--watch` | Watch the folder in real time. |
| `-u`, `--undo` | Restore the last batch of moved files. |
| `-c`, `--config <FILE>` | Use a different config file. |
| `--history <FILE>` | Use a different undo-history file. |
| `--log-file <FILE>` | Also append plain-text output to a log file. |
| `-q`, `--quiet` | Only print warnings and errors. |
| `-v`, `--verbose` | Also list skipped files and the reason each was skipped. |
| `--no-color` | Disable colours (the `NO_COLOR` environment variable is honoured too). |
| `-h`, `--help` / `-V`, `--version` | Help and version. |

Example:

```text
> auto-file-organizer --dry-run
Auto File Organizer v1.0.0
  Folder: C:\Users\you\Downloads
  Config: C:\Users\you\AppData\Roaming\auto-file-organizer\config.toml
  DRY RUN: nothing will be moved or created

  Images      photo.jpg -> Images\photo.jpg
  Documents   report.pdf -> Documents\report (1).pdf (renamed: name already taken)
  Installers  setup.exe -> Installers\setup.exe

Would move 3 files (1 renamed), skipped 1, 0 errors.
Run again without --dry-run to apply.
```

### Exit codes

| Code | Meaning |
|---|---|
| `0` | Success. |
| `1` | Fatal error, such as a missing folder, invalid config or corrupt history. |
| `2` | Finished, but some files could not be moved or restored (see the error lines). |

## How watch mode works

1. Files already in the folder are sorted immediately.
2. The tool listens for file-system events in the folder (not its sub-folders).
3. After the folder has been quiet for `settle_ms` (2 s by default), it runs a sorting pass. If changes never stop, it sorts anyway after `max_wait_ms`.
4. Unfinished downloads are skipped. When Chrome or Edge renames `file.pdf.crdownload` to `file.pdf`, or Firefox renames `file.pdf.part`, that rename starts a new pass.
5. Files that were busy (open in another program, or still downloading) are retried every `retry_ms`.

Each pass that moves something is saved as its own batch, so `--undo` reverts the most recent pass.

> **Tip:** stop watch mode before running `--undo`. Otherwise the watcher will see the restored files and sort them again.

## Configuration (`config.toml`)

On first run a commented default config is written to:

```text
%APPDATA%\auto-file-organizer\config.toml
```

The startup banner always shows which config file is in use. Edit it to change the
rules; changes take effect the next time the tool starts.

```toml
other_folder = "Other"        # files matching no category
skip_hidden = true            # skip hidden/system files and dot-files
ignore_extensions = ["crdownload", "part", "partial", "tmp", "temp", "download", "opdownload", "!ut", "aria2"]
ignore_files = ["desktop.ini", "thumbs.db"]
ignore_prefixes = ["~$"]

[watch]
settle_ms = 2000
max_wait_ms = 30000
retry_ms = 5000

[[categories]]
name = "Images"
extensions = ["jpg", "jpeg", "png", "gif", "webp", "heic", "svg"]

[[categories]]
name = "Ebooks"                 # add your own categories
extensions = ["epub", "mobi", "azw3"]

[[categories]]
name = "Backups"
extensions = ["tar.gz", "bak"]  # multi-part extensions work
```

Rules:

- Extensions are case-insensitive and can be written with or without the dot (`".PDF"` is the same as `"pdf"`).
- The **longest matching extension wins**, so a `tar.gz` rule beats a `gz` rule. If two categories match equally, the one listed first wins.
- If you define any `[[categories]]`, they **replace** the whole default list. Copy the defaults from the generated file and edit them.
- Category names must be valid Windows folder names. Reserved names such as `CON` and invalid characters are rejected with a clear error.
- Unknown keys are rejected, which catches typos.

Default categories:

| Folder | Extensions (abridged) |
|---|---|
| Images | jpg, jpeg, png, gif, bmp, tiff, webp, avif, heic, svg, ico, psd, raw, … |
| Documents | pdf, doc(x), odt, rtf, txt, md, xls(x), csv, ppt(x), epub, … |
| Videos | mp4, mkv, avi, mov, wmv, flv, webm, m4v, mpg, … |
| Audio | mp3, wav, flac, aac, ogg, opus, wma, m4a, … |
| Archives | zip, rar, 7z, tar, gz, tgz, bz2, xz, iso, tar.gz, … |
| Installers | exe, msi, msix, appx, apk, dmg, deb, rpm, … |
| Code | rs, py, js, ts, java, c, cpp, cs, go, html, css, json, yaml, ps1, … |
| Other | everything else |

## Run automatically at Windows startup

All methods below use `auto-file-organizer-silent.exe --watch`, so no console window
appears. Output is written to:

```text
%LOCALAPPDATA%\auto-file-organizer\organizer.log
```

The log is rotated to `organizer.log.old` once it grows past 5 MB.

> Before setting this up, run the console version once (`auto-file-organizer --dry-run`)
> to check your config. The silent build cannot show argument errors.

### Option A: install script (recommended)

From the folder containing the `.exe` files and scripts, or from the project root after `cargo build --release`:

```powershell
# Startup-folder shortcut (no admin rights needed)
powershell -ExecutionPolicy Bypass -File .\scripts\install-startup.ps1

# or: a Task Scheduler task that restarts itself if it ever stops
powershell -ExecutionPolicy Bypass -File .\scripts\install-startup.ps1 -Method Task

# watch a different folder
powershell -ExecutionPolicy Bypass -File .\scripts\install-startup.ps1 -Folder "D:\Downloads"
```

The script also starts the organizer right away. To remove it:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\uninstall-startup.ps1
```

### Option B: Startup folder, by hand

1. Press **Win + R**, type `shell:startup` and press Enter.
2. Right-click inside the folder, then choose **New > Shortcut**.
3. For the location, enter (adjust the path):
   `"C:\Tools\AutoFileOrganizer\auto-file-organizer-silent.exe" --watch`
4. Name it **Auto File Organizer**. It starts at your next sign-in; double-click it to start it now.

### Option C: Task Scheduler, by hand

```powershell
schtasks /Create /TN "Auto File Organizer" /SC ONLOGON /RL LIMITED /F ^
  /TR "\"C:\Tools\AutoFileOrganizer\auto-file-organizer-silent.exe\" --watch"
```

(Creating logon tasks with `schtasks` may require an elevated terminal. The install
script's `-Method Task` uses the PowerShell ScheduledTasks module instead.)

To stop the background copy at any time:

```powershell
Stop-Process -Name auto-file-organizer-silent
```

## Files the tool uses

| File | Location | Purpose |
|---|---|---|
| Config | `%APPDATA%\auto-file-organizer\config.toml` | Sorting rules (`--config` to override). |
| Undo history | `%LOCALAPPDATA%\auto-file-organizer\history.json` | Last 100 batches of moves (`--history` to override). |
| Log (silent build) | `%LOCALAPPDATA%\auto-file-organizer\organizer.log` | Background output (`--log-file` to override). |

The history is plain JSON. Each batch records the original and new path of every file,
plus the category folders it created. `--undo`:

- moves files back to their original names. If a name has been reused in the meantime, the file is restored as `name (1).ext`, so nothing is overwritten;
- removes category folders that the batch created and that are now empty;
- reports files that were moved or deleted since then, and skips them;
- keeps any file it could not restore (for example, because it is open) in the history, so you can run `--undo` again.

The history file is written atomically. If it is ever corrupt, the tool stops with an
error instead of overwriting it.

## Troubleshooting

- **"cannot find your Downloads folder":** pass the folder explicitly: `auto-file-organizer "C:\Users\you\Downloads"`. The tool asks Windows for the real Downloads location, so a relocated Downloads folder works too.
- **A file isn't moved:** run with `--verbose` to see why each file was skipped (in use, hidden, still downloading, …).
- **No colours or odd characters in old consoles:** use `--no-color` or Windows Terminal.
- **Moving files to category folders on another drive:** if a category folder is a junction to another drive, files are copied and the original is then deleted.

## Project layout

```text
src/
  main.rs         console executable
  bin/silent.rs   windowless executable (Windows GUI subsystem)
  app.rs          wiring + terminal output
  cli.rs          clap argument definitions
  config.rs       config.toml model, defaults, validation, matching
  organizer.rs    one sorting pass (skip rules, duplicate-safe moves)
  fsops.rs        no-clobber move, "file (1).ext" naming, hidden/in-use checks
  history.rs      JSON undo log + undo
  watch.rs        notify-based watch loop
  logger.rs       console + log-file output
assets/default_config.toml   template written on first run
scripts/                     startup install/uninstall scripts
tests/cli.rs                 end-to-end tests against the real binary
```

## License

MIT
