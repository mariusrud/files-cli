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

    /// What is at `path`, `None` when nothing is: a symlink is itself (`link` set, the kind of
    /// its target), with its target's size and date modified. Reading metadata never downloads a
    /// cloud placeholder. The sort reads size and date through it; jobs read what a name holds.
    fn stat(&self, path: &Path) -> Option<Entry> {
        let m = std::fs::symlink_metadata(path).ok()?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let link = m.file_type().is_symlink();
        let target = if link { std::fs::metadata(path).ok() } else { Some(m.clone()) };
        let kind = match &target {
            Some(t) if t.is_dir() => Kind::Dir,
            Some(t) if t.is_file() => Kind::File,
            _ => Kind::Other,
        };
        let shown = target.as_ref().unwrap_or(&m);
        Some(Entry { name, kind, link, size: shown.len(), modified: shown.modified().ok() })
    }

    // ---- for jobs (`jobs.rs`) and the clipboard ----

    /// Which volume `path` is on: a move across volumes is a copy, then a trash.
    fn volume(&self, path: &Path) -> io::Result<u64>;
    /// Renames within a volume. Never replaces: an existing `to` fails with `AlreadyExists`.
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn create_dir(&self, path: &Path) -> io::Result<()>;
    /// Copies one file (a symlink as a link) to a new `to`, calling `progress(done, total)` in
    /// bytes as it goes; `false` stops it with `Interrupted`. A cloud placeholder downloads, as
    /// Finder's copy does.
    fn copy_file(&self, from: &Path, to: &Path, progress: &mut dyn FnMut(u64, u64) -> bool) -> io::Result<()>;
    /// Deletes what a job wrote under a temp name (a `TEMP_MARK` name) and refuses anything else:
    /// the user's items go to the Trash.
    fn remove_temp(&self, path: &Path) -> io::Result<()>;
    /// Moves items to the Trash. Today the system call (no Put Back); ticket 06 swaps in Finder.
    fn trash(&self, paths: &[PathBuf]) -> anyhow::Result<()>;
    /// Puts text on the macOS pasteboard.
    fn set_pasteboard(&self, text: &str) -> anyhow::Result<()>;
}

/// Every temp name a job writes starts with this, so a cleanup never touches anything else.
pub const TEMP_MARK: &str = ".files-part-";

/// Whether `path` carries a job's temp name.
pub fn is_temp(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n.to_string_lossy().starts_with(TEMP_MARK))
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

    fn volume(&self, path: &Path) -> io::Result<u64> {
        use std::os::unix::fs::MetadataExt;
        Ok(std::fs::symlink_metadata(path)?.dev())
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(io::Error::other);
        let (f, t) = (c(from)?, c(to)?);
        // SAFETY: two valid NUL-terminated paths.
        if unsafe { libc::renamex_np(f.as_ptr(), t.as_ptr(), libc::RENAME_EXCL) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    fn create_dir(&self, path: &Path) -> io::Result<()> {
        std::fs::create_dir(path)
    }

    fn copy_file(&self, from: &Path, to: &Path, progress: &mut dyn FnMut(u64, u64) -> bool) -> io::Result<()> {
        use std::io::{Read, Write};
        let meta = std::fs::symlink_metadata(from)?;
        if meta.file_type().is_symlink() {
            return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
        }
        materialise_on_this_thread();
        let total = meta.len();
        let mut r = std::fs::File::open(from)?;
        let mut w = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
        let mut buf = vec![0u8; 1 << 20];
        let mut done = 0u64;
        loop {
            let n = r.read(&mut buf)?;
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n])?;
            done += n as u64;
            if !progress(done, total) {
                return Err(io::ErrorKind::Interrupted.into());
            }
        }
        w.set_permissions(meta.permissions())?;
        if let Ok(m) = meta.modified() {
            w.set_modified(m)?;
        }
        Ok(())
    }

    fn remove_temp(&self, path: &Path) -> io::Result<()> {
        if !is_temp(path) {
            return Err(io::Error::other(format!("not a temp item: {}", path.display())));
        }
        match std::fs::symlink_metadata(path)? {
            m if m.is_dir() => std::fs::remove_dir_all(path),
            _ => std::fs::remove_file(path),
        }
    }

    fn trash(&self, paths: &[PathBuf]) -> anyhow::Result<()> {
        // macOS's `trash` command: the system's trash call, one call for every item.
        let out = Command::new("/usr/bin/trash").args(paths).stdin(Stdio::null()).output()?;
        if !out.status.success() {
            anyhow::bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(())
    }

    fn set_pasteboard(&self, text: &str) -> anyhow::Result<()> {
        use std::io::Write;
        let mut child = Command::new("pbcopy").stdin(Stdio::piped()).stdout(Stdio::null()).spawn()?;
        child.stdin.take().expect("piped").write_all(text.as_bytes())?;
        child.wait()?;
        Ok(())
    }
}

/// Lets this thread read cloud placeholders, downloading them, whatever the process-wide
/// policy says (ticket 04 blocks such reads for browsing). Only copies call it.
fn materialise_on_this_thread() {
    const IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES: libc::c_int = 3;
    const IOPOL_SCOPE_THREAD: libc::c_int = 1;
    const IOPOL_MATERIALIZE_DATALESS_FILES_ON: libc::c_int = 2;
    unsafe extern "C" {
        fn setiopolicy_np(iotype: libc::c_int, scope: libc::c_int, policy: libc::c_int) -> libc::c_int;
    }
    // SAFETY: a plain syscall wrapper on constants from <sys/resource.h>.
    unsafe {
        setiopolicy_np(
            IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
            IOPOL_SCOPE_THREAD,
            IOPOL_MATERIALIZE_DATALESS_FILES_ON,
        );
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
