//! `Fs`, the one seam between the app and the Mac: everything `files` asks of the disk and of
//! macOS goes through it. `LocalFs` is the real one; tests wrap it on a temp dir and fake the
//! Mac-only parts (`tests/common`). The trait grows one ticket at a time, only as far as a ticket
//! needs.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::SystemTime;

/// What a row is. A symlink is the kind of its target, with `link` set; a broken link is `Other`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dir,
    File,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub link: bool,
    /// Bytes and date modified (a symlink's target's), filled by `Fs::stat` only when the sort
    /// needs them; otherwise 0 and `None`. Folders' sizes are ignored.
    pub size: u64,
    pub modified: Option<SystemTime>,
}

impl Entry {
    pub fn is_dir(&self) -> bool {
        self.kind == Kind::Dir
    }
}

/// Why a folder can't be listed. Each is shown in the folder's column, never as a popup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListError {
    /// macOS privacy (TCC) blocks it: the process lacks Full Disk Access (EPERM).
    Privacy,
    /// An ordinary permission denial (EACCES).
    Denied,
    /// The folder no longer exists.
    Gone,
    Other(String),
}

impl ListError {
    pub fn from_io(e: &io::Error) -> ListError {
        match e.raw_os_error() {
            Some(libc::EPERM) => ListError::Privacy,
            Some(libc::EACCES) => ListError::Denied,
            Some(libc::ENOENT) | Some(libc::ENOTDIR) => ListError::Gone,
            _ => ListError::Other(e.to_string()),
        }
    }
}

pub trait Fs: Send + Sync {
    /// The folder's entries, unsorted.
    fn list(&self, dir: &Path) -> Result<Vec<Entry>, ListError>;
    /// Whether a folder exists at `path` (following links).
    fn is_dir(&self, path: &Path) -> bool;
    /// A symlink's target, absolute and resolved.
    fn resolve(&self, path: &Path) -> io::Result<PathBuf>;
    /// Opens with the default app (a folder opens in Finder).
    fn open(&self, path: &Path) -> anyhow::Result<()>;
    /// Shows the item selected in a Finder window.
    fn reveal(&self, path: &Path) -> anyhow::Result<()>;
    /// Asks which app to open it with (macOS's own chooser), then opens it there.
    fn open_with(&self, path: &Path) -> anyhow::Result<()>;
    /// Quick Look's preview panel.
    fn quick_look(&self, path: &Path) -> anyhow::Result<()>;
    /// Size and date modified, following a symlink. Reading metadata never downloads a cloud
    /// placeholder.
    fn stat(&self, path: &Path) -> (u64, Option<SystemTime>) {
        match std::fs::metadata(path) {
            Ok(m) => (m.len(), m.modified().ok()),
            Err(_) => (0, None),
        }
    }
}

pub struct LocalFs;

/// Starts a program detached from the TUI: no terminal I/O, not waited for.
fn spawn(cmd: &mut Command) -> anyhow::Result<()> {
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    Ok(())
}

impl Fs for LocalFs {
    fn list(&self, dir: &Path) -> Result<Vec<Entry>, ListError> {
        let rd = std::fs::read_dir(dir).map_err(|e| ListError::from_io(&e))?;
        let mut out = Vec::new();
        for de in rd {
            let de = de.map_err(|e| ListError::from_io(&e))?;
            // The directory entry's own type: no stat per row, except for symlinks. Size and date
            // come from `Fs::stat`, only when the sort needs them.
            let Ok(ft) = de.file_type() else { continue };
            let name = de.file_name().to_string_lossy().into_owned();
            let (kind, link) = if ft.is_symlink() {
                let kind = match std::fs::metadata(de.path()) {
                    Ok(m) if m.is_dir() => Kind::Dir,
                    Ok(m) if m.is_file() => Kind::File,
                    _ => Kind::Other,
                };
                (kind, true)
            } else if ft.is_dir() {
                (Kind::Dir, false)
            } else if ft.is_file() {
                (Kind::File, false)
            } else {
                (Kind::Other, false)
            };
            let (size, modified) = (0, None);
            out.push(Entry { name, kind, link, size, modified });
        }
        Ok(out)
    }

    fn is_dir(&self, path: &Path) -> bool {
        path.is_dir()
    }

    fn resolve(&self, path: &Path) -> io::Result<PathBuf> {
        std::fs::canonicalize(path)
    }

    fn open(&self, path: &Path) -> anyhow::Result<()> {
        spawn(Command::new("open").arg(path))
    }

    fn reveal(&self, path: &Path) -> anyhow::Result<()> {
        spawn(Command::new("open").arg("-R").arg(path))
    }

    fn open_with(&self, path: &Path) -> anyhow::Result<()> {
        // macOS's "Choose Application" dialog, then `open -a`. Runs off the UI thread: the dialog
        // waits for the user.
        let path = path.to_path_buf();
        std::thread::spawn(move || {
            let chosen = Command::new("osascript")
                .args(["-e", "POSIX path of (choose application with prompt \"Open with\" as alias)"])
                .stderr(Stdio::null())
                .output();
            if let Ok(out) = chosen
                && out.status.success()
            {
                let app = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !app.is_empty() {
                    let _ = spawn(Command::new("open").arg("-a").arg(app).arg(&path));
                }
            }
        });
        Ok(())
    }

    fn quick_look(&self, path: &Path) -> anyhow::Result<()> {
        spawn(Command::new("qlmanage").arg("-p").arg(path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errno_says_which_denial() {
        assert_eq!(ListError::from_io(&io::Error::from_raw_os_error(libc::EPERM)), ListError::Privacy);
        assert_eq!(ListError::from_io(&io::Error::from_raw_os_error(libc::EACCES)), ListError::Denied);
        assert_eq!(ListError::from_io(&io::Error::from_raw_os_error(libc::ENOENT)), ListError::Gone);
    }
}
