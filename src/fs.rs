//! `Fs`, the one seam between the app and the Mac: everything `files` asks of the disk and of
//! macOS goes through it. `LocalFs` is the real one; tests wrap it on a temp dir and fake the
//! Mac-only parts (`tests/common`). The trait grows one ticket at a time, only as far as a ticket
//! needs.

use std::io::{self, Read};
use std::os::macos::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant, SystemTime};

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
    /// A cloud placeholder (online only): shown with `☁`, never read.
    pub dataless: bool,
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
    /// An online-only folder: enumerating it would download it, which `guard_io` refuses
    /// (EDEADLK). The flag check should have kept it from being listed at all.
    OnlineOnly,
    Other(String),
}

impl ListError {
    pub fn from_io(e: &io::Error) -> ListError {
        match e.raw_os_error() {
            Some(libc::EPERM) => ListError::Privacy,
            Some(libc::EACCES) => ListError::Denied,
            Some(libc::ENOENT) | Some(libc::ENOTDIR) => ListError::Gone,
            Some(libc::EDEADLK) => ListError::OnlineOnly,
            _ => ListError::Other(e.to_string()),
        }
    }
}

/// Whether an item's content is on this Mac. Known from file flags and the file manager, never
/// from reading the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cloud {
    /// Not a cloud item.
    Local,
    /// Online only: a placeholder whose content is not here (`dataless`). Never read.
    Placeholder,
    /// A cloud item whose content is here.
    Downloaded,
}

/// What info shows about an item. Gathered from metadata only: nothing here reads content.
#[derive(Debug, Clone)]
pub struct Meta {
    pub kind: Kind,
    /// Finder's name for the kind: "Folder", "PNG image".
    pub kind_name: String,
    /// Bytes; for a placeholder, the size it will have once downloaded.
    pub size: u64,
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
    /// A symlink's target, as the link spells it.
    pub link: Option<PathBuf>,
    pub cloud: Cloud,
}

/// `SF_DATALESS` in `st_flags`: the content is not on disk (ticket 01; `sys/stat.h`).
pub const SF_DATALESS: u32 = 0x4000_0000;

const IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES: i32 = 3;
const IOPOL_SCOPE_PROCESS: i32 = 0;
const IOPOL_MATERIALIZE_DATALESS_FILES_OFF: i32 = 1;

unsafe extern "C" {
    fn setiopolicy_np(iotype: i32, scope: i32, policy: i32) -> i32;
}

/// The backstop behind the flag check (ADR `2026-12-07_cloud-placeholders-never-read`): from here
/// on, reading a dataless file in this process, or in a child such as ripgrep, fails with
/// `EDEADLK` instead of downloading it. Called first thing in `main`.
pub fn guard_io() -> io::Result<()> {
    let r = unsafe {
        setiopolicy_np(
            IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES,
            IOPOL_SCOPE_PROCESS,
            IOPOL_MATERIALIZE_DATALESS_FILES_OFF,
        )
    };
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

unsafe extern "C" {
    fn getiopolicy_np(iotype: i32, scope: i32) -> i32;
}

/// Whether `guard_io` holds in this process: content search refuses to run without it.
pub fn io_guarded() -> bool {
    let policy = unsafe { getiopolicy_np(IOPOL_TYPE_VFS_MATERIALIZE_DATALESS_FILES, IOPOL_SCOPE_PROCESS) };
    policy == IOPOL_MATERIALIZE_DATALESS_FILES_OFF
}

/// A line content search found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    pub line: u64,
    pub text: String,
}

fn dataless(m: &std::fs::Metadata) -> bool {
    m.st_flags() & SF_DATALESS != 0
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
        let dataless = dataless(shown);
        Some(Entry { name, kind, link, size: shown.len(), modified: shown.modified().ok(), dataless })
    }
    /// What info shows, from metadata alone (a symlink: its target's, with `link` set).
    fn meta(&self, path: &Path) -> io::Result<Meta>;
    /// Up to `max` bytes from the start of a file. The caller checks `meta` first: never called
    /// on a placeholder, and refuses one if it is.
    fn read_head(&self, path: &Path, max: usize) -> io::Result<Vec<u8>>;
    /// A folder's total size, walking it with metadata only (slow: run it off the UI thread).
    fn dir_size(&self, path: &Path) -> u64;
    /// Downloads a placeholder, waiting until its content is here.
    fn download(&self, path: &Path) -> anyhow::Result<()>;
    /// Removes a cloud file's downloaded copy, leaving a placeholder, and checks that it held.
    fn evict(&self, path: &Path) -> anyhow::Result<()>;
    /// Spotlight's find by name across the disk: names containing `name`. Stops early when
    /// `stop` is set.
    fn spotlight(&self, name: &str, stop: &AtomicBool) -> anyhow::Result<Vec<PathBuf>>;
    /// A walk of `root`'s tree for names containing `name`, hidden and gitignored paths included:
    /// what Spotlight skips (dotfiles, Google Drive). Metadata only.
    fn walk(&self, root: &Path, name: &str, stop: &AtomicBool) -> Vec<PathBuf> {
        crate::find::walk(root, name, stop)
    }
    /// Lines containing `text` in files under `root`, never reading a cloud placeholder: ripgrep
    /// runs under the I/O guard, and a placeholder's per-file error is dropped.
    fn grep(&self, root: &Path, text: &str, stop: &AtomicBool) -> anyhow::Result<Vec<Hit>>;

    // ---- for jobs (`jobs.rs`) and the clipboard ----

    /// Which volume `path` is on: a move across volumes is a copy, then a trash.
    fn volume(&self, path: &Path) -> io::Result<u64>;
    /// Renames within a volume. Never replaces: an existing `to` fails with `AlreadyExists`.
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
    fn create_dir(&self, path: &Path) -> io::Result<()>;
    /// Makes a new empty file. Never replaces: an existing `path` fails with `AlreadyExists`.
    fn create_file(&self, path: &Path) -> io::Result<()>;
    /// Copies one file (a symlink as a link) to a new `to`, calling `progress(done, total)` in
    /// bytes as it goes; `false` stops it with `Interrupted`. A cloud placeholder fails (`guard_io`):
    /// the job downloads it first (`Fs::download`), as Finder's copy does.
    fn copy_file(&self, from: &Path, to: &Path, progress: &mut dyn FnMut(u64, u64) -> bool) -> io::Result<()>;
    /// Deletes what a job wrote under a temp name (a `TEMP_MARK` name) and refuses anything else:
    /// the user's items go to the Trash.
    fn remove_temp(&self, path: &Path) -> io::Result<()>;
    /// Moves items to the Trash, where Finder's Put Back works on them (ADR
    /// `2026-12-07_trash-through-the-system-call`). Never deletes. Stops at the first failure.
    fn trash(&self, paths: &[PathBuf]) -> anyhow::Result<()>;
    /// Puts text on the macOS pasteboard.
    fn set_pasteboard(&self, text: &str) -> anyhow::Result<()>;
    /// Watches folders for changes made by anyone, reporting to `changed` from its own thread.
    fn watch(&self, changed: Changed) -> anyhow::Result<Box<dyn Watch>>;
}

/// What a watch reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// These paths changed: created, removed, renamed, written, or their cloud state.
    Paths(Vec<PathBuf>),
    /// The watch now covers exactly these folders. A change to one between its listing and this
    /// went unseen.
    Watching(Vec<PathBuf>),
    /// The watch lost track (FSEvents dropped events): list everything watched again.
    Lost,
}

pub type Changed = Arc<dyn Fn(Change) + Send + Sync>;

/// A running watch; dropping it stops it.
pub trait Watch: Send {
    /// Watches exactly these folders (each without its subfolders), dropping the others. Returns
    /// at once: the watch moves on its own thread, then reports `Change::Watching`.
    fn set(&mut self, dirs: &[PathBuf]);
}

/// `notify`'s FSEvents watcher, run on its own thread: moving it restarts the FSEvents stream,
/// too slow for key repeat. FSEvents also reports a cloud file's download and remove-download
/// (ticket 01); a change arriving from the cloud is untested, so `R` stays the backstop.
struct FsEvents {
    to: std::sync::mpsc::Sender<Vec<PathBuf>>,
}

impl Watch for FsEvents {
    fn set(&mut self, dirs: &[PathBuf]) {
        let _ = self.to.send(dirs.to_vec());
    }
}

/// The watch's thread: takes the latest set of folders asked for, moves the watch to it, and
/// says so. Ends when the app drops its `FsEvents`.
fn move_watch(
    mut watcher: notify::RecommendedWatcher,
    asks: std::sync::mpsc::Receiver<Vec<PathBuf>>,
    changed: Changed,
) {
    use notify::{PathOp, Watcher as _};
    let mut now: Vec<PathBuf> = vec![];
    while let Ok(mut dirs) = asks.recv() {
        while let Ok(later) = asks.try_recv() {
            dirs = later;
        }
        let mut ops: Vec<PathOp> =
            now.iter().filter(|d| !dirs.contains(d)).map(|d| PathOp::unwatch(d.clone())).collect();
        let added: Vec<PathBuf> = dirs.iter().filter(|d| !now.contains(d)).cloned().collect();
        ops.extend(added.iter().map(|d| PathOp::watch_non_recursive(d.clone())));
        // One stream restart for the lot. A path that fails (it vanished) is skipped and the rest
        // go on: its parent's watch reports the loss.
        while !ops.is_empty() {
            match watcher.update_paths(ops) {
                Ok(()) => break,
                Err(e) if e.origin.is_some() => ops = e.remaining,
                Err(_) => break,
            }
        }
        now = dirs;
        changed(Change::Watching(now.clone()));
    }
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
            // The directory entry's own type, and an lstat for the cloud flag (a symlink: its
            // target's). Size and date come from `Fs::stat`, only when the sort needs them.
            let Ok(ft) = de.file_type() else { continue };
            let name = de.file_name().to_string_lossy().into_owned();
            let (kind, link, meta) = if ft.is_symlink() {
                let meta = std::fs::metadata(de.path());
                let kind = match &meta {
                    Ok(m) if m.is_dir() => Kind::Dir,
                    Ok(m) if m.is_file() => Kind::File,
                    _ => Kind::Other,
                };
                (kind, true, meta)
            } else if ft.is_dir() {
                (Kind::Dir, false, de.metadata())
            } else if ft.is_file() {
                (Kind::File, false, de.metadata())
            } else {
                (Kind::Other, false, de.metadata())
            };
            // Reading the flags never downloads (ticket 01).
            let dataless = meta.as_ref().is_ok_and(dataless);
            let (size, modified) = (0, None);
            out.push(Entry { name, kind, link, size, modified, dataless });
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

    fn create_file(&self, path: &Path) -> io::Result<()> {
        std::fs::OpenOptions::new().write(true).create_new(true).open(path).map(drop)
    }

    fn copy_file(&self, from: &Path, to: &Path, progress: &mut dyn FnMut(u64, u64) -> bool) -> io::Result<()> {
        use std::io::{Read, Write};
        let meta = std::fs::symlink_metadata(from)?;
        if meta.file_type().is_symlink() {
            return std::os::unix::fs::symlink(std::fs::read_link(from)?, to);
        }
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
        for p in paths {
            LocalFs::trash_one(p)?;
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

    fn watch(&self, changed: Changed) -> anyhow::Result<Box<dyn Watch>> {
        use notify::EventKind;
        let report = changed.clone();
        let watcher = notify::recommended_watcher(move |r: notify::Result<notify::Event>| match r {
            Ok(e) if e.need_rescan() => report(Change::Lost),
            Ok(e) if matches!(e.kind, EventKind::Access(_)) => {}
            Ok(e) => report(Change::Paths(e.paths)),
            Err(_) => report(Change::Lost),
        })?;
        let (to, asks) = std::sync::mpsc::channel();
        std::thread::spawn(move || move_watch(watcher, asks, changed));
        Ok(Box::new(FsEvents { to }))
    }

    fn meta(&self, path: &Path) -> io::Result<Meta> {
        let l = std::fs::symlink_metadata(path)?;
        let link = if l.file_type().is_symlink() { std::fs::read_link(path).ok() } else { None };
        // A link describes its target; a broken one, itself.
        let m = std::fs::metadata(path).unwrap_or(l);
        let kind = if m.is_dir() {
            Kind::Dir
        } else if m.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        let cloud = if dataless(&m) {
            Cloud::Placeholder
        } else if mac::is_ubiquitous(path) {
            Cloud::Downloaded
        } else {
            Cloud::Local
        };
        Ok(Meta {
            kind,
            kind_name: mac::kind_name(path, kind, &m),
            size: m.len(),
            created: m.created().ok(),
            modified: m.modified().ok(),
            link,
            cloud,
        })
    }

    fn read_head(&self, path: &Path, max: usize) -> io::Result<Vec<u8>> {
        if std::fs::metadata(path).is_ok_and(|m| dataless(&m)) {
            return Err(io::Error::other("online only: not read"));
        }
        let mut buf = Vec::new();
        std::fs::File::open(path)?.take(max as u64).read_to_end(&mut buf)?;
        Ok(buf)
    }

    fn dir_size(&self, path: &Path) -> u64 {
        let mut total = 0;
        let mut stack = vec![path.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for de in rd.flatten() {
                let Ok(m) = de.metadata() else { continue };
                if m.is_dir() {
                    stack.push(de.path());
                } else if m.is_file() {
                    total += m.len();
                }
            }
        }
        total
    }

    fn download(&self, path: &Path) -> anyhow::Result<()> {
        // `startDownloading…` only starts it: the content is here once the flag clears (about 1 s
        // on Google Drive, ticket 01). Until then a read fails (`guard_io`), so this waits.
        mac::start_download(path)?;
        if wait_flag(path, false, DOWNLOAD_LIMIT) {
            Ok(())
        } else {
            anyhow::bail!("still downloading after {} s; try again once it is here", DOWNLOAD_LIMIT.as_secs())
        }
    }

    fn evict(&self, path: &Path) -> anyhow::Result<()> {
        mac::evict(path)?;
        // Google Drive undoes an evict issued within ~15 s of a download (ticket 01): the flag
        // comes back, then goes again. Check that it held.
        if !wait_flag(path, true, Duration::from_secs(5)) {
            anyhow::bail!("it didn't hold: Google Drive kept the download");
        }
        std::thread::sleep(Duration::from_secs(3));
        if !std::fs::symlink_metadata(path).is_ok_and(|m| dataless(&m)) {
            anyhow::bail!("it didn't hold: Google Drive downloaded it again; try again in a few seconds");
        }
        Ok(())
    }

    fn spotlight(&self, name: &str, stop: &AtomicBool) -> anyhow::Result<Vec<PathBuf>> {
        crate::find::mdfind(name, stop)
    }

    fn grep(&self, root: &Path, text: &str, stop: &AtomicBool) -> anyhow::Result<Vec<Hit>> {
        crate::find::rg(root, text, stop)
    }
}

impl LocalFs {
    /// Moves one item to the Trash (`NSFileManager.trashItemAtURL`, which records Put Back) and
    /// returns where it went.
    pub fn trash_one(path: &Path) -> anyhow::Result<PathBuf> {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        mac::trash(path).map_err(|e| anyhow::anyhow!("{name}: {e}"))
    }
}

/// How long `Fs::download` waits for a placeholder's content before giving up.
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(120);

/// Polls the dataless flag until it is `want`, or `limit` passes. True when it got there.
fn wait_flag(path: &Path, want: bool, limit: Duration) -> bool {
    poll_until(
        || std::fs::symlink_metadata(path).is_ok_and(|m| dataless(&m) == want),
        limit,
        Duration::from_millis(250),
    )
}

/// Checks `done` every `step` until it holds (true) or `limit` passes (false).
fn poll_until(mut done: impl FnMut() -> bool, limit: Duration, step: Duration) -> bool {
    let t = Instant::now();
    loop {
        if done() {
            return true;
        }
        if t.elapsed() >= limit {
            return false;
        }
        std::thread::sleep(step);
    }
}

/// The Foundation calls: cloud state, download and evict (ticket 01's probe), Finder's kinds.
mod mac {
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    use objc2::rc::Retained;
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    use objc2_uniform_type_identifiers::UTType;

    use super::Kind;

    fn url(p: &Path) -> Retained<NSURL> {
        NSURL::fileURLWithPath(&NSString::from_str(&p.to_string_lossy()))
    }

    pub fn is_ubiquitous(p: &Path) -> bool {
        NSFileManager::defaultManager().isUbiquitousItemAtURL(&url(p))
    }

    pub fn start_download(p: &Path) -> anyhow::Result<()> {
        NSFileManager::defaultManager()
            .startDownloadingUbiquitousItemAtURL_error(&url(p))
            .map_err(|e| anyhow::anyhow!("{}", e.localizedDescription()))
    }

    pub fn evict(p: &Path) -> anyhow::Result<()> {
        NSFileManager::defaultManager()
            .evictUbiquitousItemAtURL_error(&url(p))
            .map_err(|e| anyhow::anyhow!("{}", e.localizedDescription()))
    }

    pub fn trash(p: &Path) -> Result<std::path::PathBuf, String> {
        let mut out = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url(p), Some(&mut out))
            .map_err(|e| e.localizedDescription().to_string())?;
        Ok(out.and_then(|u| u.path()).map(|s| s.to_string().into()).unwrap_or_default())
    }

    /// Finder's kind, from the name alone (Uniform Type Identifiers): nothing is read.
    pub fn kind_name(p: &Path, kind: Kind, m: &std::fs::Metadata) -> String {
        match kind {
            Kind::Dir => return "Folder".into(),
            Kind::Other => return "Other".into(),
            Kind::File => {}
        }
        let described = p
            .extension()
            .and_then(|e| UTType::typeWithFilenameExtension(&NSString::from_str(&e.to_string_lossy())))
            .filter(|t| !t.isDynamic())
            .and_then(|t| t.localizedDescription())
            .map(|d| d.to_string());
        match described {
            Some(d) => d,
            None if m.permissions().mode() & 0o111 != 0 => "Unix executable".into(),
            None => "Document".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_waits_until_the_content_is_here_and_gives_up_at_the_limit() {
        // The flag clears on the third look: the wait sees it.
        let mut looks = 0;
        let ms = Duration::from_millis;
        assert!(poll_until(
            || {
                looks += 1;
                looks == 3
            },
            ms(500),
            ms(1)
        ));
        assert_eq!(looks, 3);
        // It never clears: false once the limit passes, not before.
        let t = Instant::now();
        assert!(!poll_until(|| false, ms(50), ms(5)));
        assert!(t.elapsed() >= ms(50));
    }

    #[test]
    fn errno_says_which_denial() {
        assert_eq!(ListError::from_io(&io::Error::from_raw_os_error(libc::EPERM)), ListError::Privacy);
        assert_eq!(ListError::from_io(&io::Error::from_raw_os_error(libc::EACCES)), ListError::Denied);
        assert_eq!(ListError::from_io(&io::Error::from_raw_os_error(libc::ENOENT)), ListError::Gone);
    }
}
