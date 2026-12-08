//! The key-driven harness: the app on a throwaway temp folder, keys in, the screen out, with no
//! terminal. The disk is real (the temp dir); the Mac-only parts of `Fs` are fakes that record
//! what they were asked (`Harness::host`). Tests never open apps or touch the real state or
//! settings file.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use files::app::App;
use files::fs::{Change, Changed, Cloud, Entry, Fs, Hit, ListError, LocalFs, Meta, Watch};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
pub use ratatui::style::Color;

#[derive(Default)]
pub struct Fakes {
    /// What the app opened, revealed and so on: `open:<path>`, `reveal:<path>`…
    pub host: Mutex<Vec<String>>,
    /// Folders whose listing sleeps this long first (an unopened Google Drive folder).
    pub slow: Mutex<HashMap<PathBuf, Duration>>,
    /// Folders macOS privacy blocks.
    pub private: Mutex<HashSet<PathBuf>>,
    /// Cloud placeholders (online only), files or folders: their rows and metadata say
    /// `dataless`, and listing such a folder is a read (`reads`) that fails.
    pub dataless: Mutex<HashSet<PathBuf>>,
    /// Cloud files whose content is here (Remove download applies).
    pub downloaded: Mutex<HashSet<PathBuf>>,
    /// Every file whose content was read, and every dataless folder listed, in order.
    pub reads: Mutex<Vec<PathBuf>>,
    /// Folders whose size takes this long to compute.
    pub slow_size: Mutex<HashMap<PathBuf, Duration>>,
    /// Folders that are a second volume: a move into or out of one is across volumes.
    pub volumes: Mutex<Vec<PathBuf>>,
    /// A pause after each chunk a copy writes, so a test can catch it midway.
    pub chunk_delay: Mutex<Duration>,
    /// How long putting text on the pasteboard takes (`pbcopy` waiting on a busy pasteboard).
    pub pasteboard_delay: Mutex<Duration>,
    /// While set, a copy hangs after its first chunk, deaf to cancel: a crashed or wedged copy.
    pub stall: AtomicBool,
    /// While set, a download gives up with this error, as `LocalFs::download` does when the content
    /// doesn't arrive in time.
    pub download_fails: Mutex<Option<String>>,
    /// What the fake Spotlight has indexed; each query is recorded in `host` as `spotlight:<name>`.
    pub spotlight: Mutex<Vec<PathBuf>>,
    /// While set at start, the watch is the test's: it hears nothing on its own, and the test
    /// speaks for it (`Harness::watch_says`).
    pub manual_watch: AtomicBool,
    /// The manual watch: where it reports, and the folders the app last pointed it at.
    pub watch_to: Mutex<Option<Changed>>,
    pub watch_dirs: Arc<Mutex<Vec<PathBuf>>>,
}

struct ManualWatch(Arc<Mutex<Vec<PathBuf>>>);
impl Watch for ManualWatch {
    fn set(&mut self, dirs: &[PathBuf]) {
        *self.0.lock().unwrap() = dirs.to_vec();
    }
}

pub struct FakeFs(pub Arc<Fakes>);

impl Fs for FakeFs {
    fn list(&self, dir: &Path) -> Result<Vec<Entry>, ListError> {
        if let Some(d) = self.0.slow.lock().unwrap().get(dir).copied() {
            std::thread::sleep(d);
        }
        if self.0.private.lock().unwrap().contains(dir) {
            return Err(ListError::Privacy);
        }
        // A dataless folder (iCloud's online-only folders): enumerating it is a read, which
        // `guard_io` fails rather than downloading.
        if self.0.dataless.lock().unwrap().contains(dir) {
            self.0.reads.lock().unwrap().push(dir.to_path_buf());
            return Err(ListError::from_io(&io::Error::from_raw_os_error(libc::EDEADLK)));
        }
        let mut v = LocalFs.list(dir)?;
        let dataless = self.0.dataless.lock().unwrap();
        for e in &mut v {
            e.dataless = dataless.contains(&dir.join(&e.name));
        }
        Ok(v)
    }
    fn is_dir(&self, path: &Path) -> bool {
        LocalFs.is_dir(path)
    }
    fn resolve(&self, path: &Path) -> io::Result<PathBuf> {
        LocalFs.resolve(path)
    }
    fn open(&self, path: &Path) -> anyhow::Result<()> {
        self.record("open", path)
    }
    fn reveal(&self, path: &Path) -> anyhow::Result<()> {
        self.record("reveal", path)
    }
    fn open_with(&self, path: &Path) -> anyhow::Result<()> {
        self.record("open_with", path)
    }
    fn quick_look(&self, path: &Path) -> anyhow::Result<()> {
        self.record("quick_look", path)
    }
    fn stat(&self, path: &Path) -> Option<Entry> {
        let mut e = LocalFs.stat(path)?;
        e.dataless = self.0.dataless.lock().unwrap().contains(path);
        Some(e)
    }
    fn volume(&self, path: &Path) -> io::Result<u64> {
        LocalFs.volume(path)?;
        let second = self.0.volumes.lock().unwrap().iter().any(|v| path.starts_with(v));
        Ok(u64::from(second))
    }
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        // A rename can't cross volumes.
        if self.volume(from)? != self.volume(to.parent().unwrap())? {
            return Err(io::Error::from_raw_os_error(libc::EXDEV));
        }
        LocalFs.rename(from, to)
    }
    fn create_dir(&self, path: &Path) -> io::Result<()> {
        LocalFs.create_dir(path)
    }
    fn create_file(&self, path: &Path) -> io::Result<()> {
        LocalFs.create_file(path)
    }
    fn copy_file(&self, from: &Path, to: &Path, progress: &mut dyn FnMut(u64, u64) -> bool) -> io::Result<()> {
        // `guard_io`: reading a placeholder fails rather than downloading it.
        if self.0.dataless.lock().unwrap().contains(from) {
            return Err(io::Error::from_raw_os_error(libc::EDEADLK));
        }
        self.0.reads.lock().unwrap().push(from.to_path_buf());
        let delay = *self.0.chunk_delay.lock().unwrap();
        LocalFs.copy_file(from, to, &mut |done, total| {
            while self.0.stall.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
            std::thread::sleep(delay);
            progress(done, total)
        })
    }
    fn remove_temp(&self, path: &Path) -> io::Result<()> {
        LocalFs.remove_temp(path)
    }
    /// The fake Trash: records `trash:<path>` and takes the item off the disk.
    fn trash(&self, paths: &[PathBuf]) -> anyhow::Result<()> {
        for p in paths {
            self.record("trash", p)?;
            if p.is_dir() { std::fs::remove_dir_all(p)? } else { std::fs::remove_file(p)? }
        }
        Ok(())
    }
    fn set_pasteboard(&self, text: &str) -> anyhow::Result<()> {
        std::thread::sleep(*self.0.pasteboard_delay.lock().unwrap());
        self.0.host.lock().unwrap().push(format!("pasteboard:{text}"));
        Ok(())
    }
    fn meta(&self, path: &Path) -> io::Result<Meta> {
        let mut m = LocalFs.meta(path)?;
        m.cloud = if self.0.dataless.lock().unwrap().contains(path) {
            Cloud::Placeholder
        } else if self.0.downloaded.lock().unwrap().contains(path) {
            Cloud::Downloaded
        } else {
            Cloud::Local
        };
        Ok(m)
    }
    fn read_head(&self, path: &Path, max: usize) -> io::Result<Vec<u8>> {
        // Recorded before anything else, so a read of a placeholder can't go unseen.
        self.0.reads.lock().unwrap().push(path.to_path_buf());
        LocalFs.read_head(path, max)
    }
    fn dir_size(&self, path: &Path) -> u64 {
        if let Some(d) = self.0.slow_size.lock().unwrap().get(path).copied() {
            std::thread::sleep(d);
        }
        LocalFs.dir_size(path)
    }
    fn spotlight(&self, name: &str, _stop: &AtomicBool) -> anyhow::Result<Vec<PathBuf>> {
        self.0.host.lock().unwrap().push(format!("spotlight:{name}"));
        let name = name.to_lowercase();
        let indexed = self.0.spotlight.lock().unwrap();
        Ok(indexed
            .iter()
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase().contains(&name)))
            .cloned()
            .collect())
    }
    /// Real ripgrep on the scratch tree, as `files` runs it: under the I/O guard, so a
    /// placeholder's read fails (`EDEADLK`) and nothing of it is read or found. The scratch
    /// "placeholders" are ordinary files, so the fake drops their hits as the guard would.
    fn grep(&self, root: &Path, text: &str, stop: &AtomicBool) -> anyhow::Result<Vec<Hit>> {
        files::fs::guard_io()?;
        let dataless = self.0.dataless.lock().unwrap().clone();
        let mut hits = LocalFs.grep(root, text, stop)?;
        hits.retain(|h| !dataless.contains(&h.path));
        Ok(hits)
    }
    fn download(&self, path: &Path) -> anyhow::Result<()> {
        self.record("download", path)?;
        if let Some(e) = self.0.download_fails.lock().unwrap().clone() {
            anyhow::bail!(e);
        }
        self.0.dataless.lock().unwrap().remove(path);
        self.0.downloaded.lock().unwrap().insert(path.to_path_buf());
        Ok(())
    }
    /// The real watch (FSEvents on the scratch tree), unless `manual_watch`.
    fn watch(&self, changed: Changed) -> anyhow::Result<Box<dyn Watch>> {
        if self.0.manual_watch.load(Ordering::SeqCst) {
            *self.0.watch_to.lock().unwrap() = Some(changed);
            return Ok(Box::new(ManualWatch(self.0.watch_dirs.clone())));
        }
        LocalFs.watch(changed)
    }
    fn evict(&self, path: &Path) -> anyhow::Result<()> {
        self.record("evict", path)?;
        self.0.downloaded.lock().unwrap().remove(path);
        self.0.dataless.lock().unwrap().insert(path.to_path_buf());
        Ok(())
    }
}

impl FakeFs {
    fn record(&self, what: &str, path: &Path) -> anyhow::Result<()> {
        self.0.host.lock().unwrap().push(format!("{what}:{}", path.display()));
        Ok(())
    }
}

pub struct Harness {
    pub app: App,
    /// The scratch folder the app browses, canonical (macOS's /var is /private/var).
    pub root: PathBuf,
    pub fakes: Arc<Fakes>,
    pub state: PathBuf,
    /// The settings file (beside the state file, in its own temp dir).
    pub settings: PathBuf,
    _dirs: (tempfile::TempDir, tempfile::TempDir),
}

/// A scratch tree: `make(root)` fills it, then the app opens on `root.join(start)`.
pub fn harness(make: impl FnOnce(&Path), start: &str) -> Harness {
    harness_with(make, start, |_| {})
}

/// `harness`, with the fakes set up (slow or private folders) before the app's first listing.
pub fn harness_with(make: impl FnOnce(&Path), start: &str, fake: impl FnOnce(&Fakes)) -> Harness {
    // The scratch folder sits two private folders deep, so neither its parent column nor, one `h`
    // up, its parent's parent column is the shared temp folder, which can hold 100,000+ entries
    // (`tui.rs::the_scratch_folders_parent_and_grandparent_hold_only_it`). Named, not tempdir()'s
    // `.tmp…`: a dot name is hidden in its own parent column.
    let dir = tempfile::tempdir().unwrap();
    let state_dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap().join("scratch").join("files-test");
    std::fs::create_dir_all(&root).unwrap();
    make(&root);
    let fakes = Arc::new(Fakes::default());
    fake(&fakes);
    let state = state_dir.path().join("state.json");
    let settings = state_dir.path().join("settings.toml");
    let app = App::new(Arc::new(FakeFs(fakes.clone())), &root.join(start), state.clone(), settings.clone());
    let mut h = Harness { app, root, fakes, state, settings, _dirs: (dir, state_dir) };
    // The start-up sweep is a job: let it finish.
    h.settle();
    h
}

impl Harness {
    /// The same scratch tree and state file, opened afresh: a restart.
    pub fn restart(self, start: &str) -> Harness {
        let Harness { mut app, root, fakes, state, settings, _dirs } = self;
        app.save_state().unwrap();
        let app = App::new(Arc::new(FakeFs(fakes.clone())), &root.join(start), state.clone(), settings.clone());
        let mut h = Harness { app, root, fakes, state, settings, _dirs };
        h.settle();
        h
    }

    /// Sends keys, letting every listing land after each (as a person would wait to see it).
    pub fn keys(&mut self, ks: impl IntoIterator<Item = KeyEvent>) -> &mut Self {
        for k in ks {
            self.app.handle_key(k);
            self.app.wait();
        }
        self
    }

    /// Sends keys without waiting for listings: what happens while a folder is still loading.
    pub fn keys_now(&mut self, ks: impl IntoIterator<Item = KeyEvent>) -> &mut Self {
        for k in ks {
            self.app.handle_key(k);
            self.app.poll();
        }
        self
    }

    /// Waits for every job to finish, then for the listings it refreshed.
    pub fn settle(&mut self) -> &mut Self {
        self.app.wait_jobs();
        self
    }

    /// Polls the app until `done` holds, failing after 10 s.
    pub fn until(&mut self, what: &str, done: impl Fn(&mut Harness) -> bool) -> &mut Self {
        let t = Instant::now();
        while !done(self) {
            assert!(t.elapsed() < Duration::from_secs(10), "still waiting for {what}");
            self.app.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        self
    }

    /// Every name in a scratch folder, hidden ones too, sorted.
    pub fn names(&self, rel: &str) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.root.join(rel))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    pub fn screen(&mut self) -> String {
        self.screen_sized(120, 24)
    }

    pub fn screen_sized(&mut self, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| files::ui::draw(f, &mut self.app)).unwrap();
        let buf = t.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// The foreground colour of the first cell where `needle` starts on screen.
    pub fn fg_of(&mut self, needle: &str) -> Option<Color> {
        let mut t = Terminal::new(TestBackend::new(120, 24)).unwrap();
        t.draw(|f| files::ui::draw(f, &mut self.app)).unwrap();
        let buf = t.backend().buffer().clone();
        for y in 0..buf.area.height {
            let row: Vec<String> = (0..buf.area.width).map(|x| buf[(x, y)].symbol().to_string()).collect();
            let line = row.concat();
            if let Some(byte) = line.find(needle) {
                // Cells are one symbol each; count symbols up to the byte offset.
                let mut x = 0;
                let mut acc = 0;
                while acc < byte {
                    acc += row[x].len();
                    x += 1;
                }
                return Some(buf[(x as u16, y)].fg);
            }
        }
        None
    }

    /// The highlighted row's name, `-` for none.
    pub fn selected(&self) -> String {
        self.app.selected().map(|e| e.name.clone()).unwrap_or_else(|| "-".into())
    }

    /// Where the app is, relative to the scratch root.
    pub fn at(&self) -> String {
        self.app
            .cwd
            .strip_prefix(&self.root)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| self.app.cwd.display().to_string())
    }

    pub fn host(&self) -> Vec<String> {
        self.fakes.host.lock().unwrap().clone()
    }

    /// Speaks for the manual watch (`Fakes::manual_watch`), then takes what it set off.
    pub fn watch_says(&mut self, c: Change) -> &mut Self {
        let to = self.fakes.watch_to.lock().unwrap().clone().expect("a manual watch");
        to(c);
        self.app.poll();
        self.app.wait();
        self
    }

    /// The folders the app last pointed the manual watch at.
    pub fn watch_dirs(&self) -> Vec<PathBuf> {
        self.fakes.watch_dirs.lock().unwrap().clone()
    }

    /// The key bar, each hint as "key word": `l go in`.
    pub fn bar(&self) -> Vec<String> {
        self.app.hints().iter().map(|(k, w)| format!("{k} {w}")).collect()
    }

    /// The key bar's keys alone.
    pub fn bar_keys(&self) -> Vec<String> {
        self.app.hints().into_iter().map(|(k, _)| k).collect()
    }

    /// A path in the scratch tree, as the fakes record it.
    pub fn path(&self, rel: &str) -> String {
        self.root.join(rel).display().to_string()
    }
}

pub fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}
pub fn ch(c: char) -> KeyEvent {
    key(KeyCode::Char(c))
}
pub fn shift(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::SHIFT)
}
pub fn ctrl(c: char) -> KeyEvent {
    KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
}

/// Folders and files from paths: a trailing `/` makes a folder.
pub fn tree(root: &Path, paths: &[&str]) {
    for p in paths {
        let full = root.join(p);
        if p.ends_with('/') {
            std::fs::create_dir_all(&full).unwrap();
        } else {
            std::fs::create_dir_all(full.parent().unwrap()).unwrap();
            std::fs::write(&full, p.as_bytes()).unwrap();
        }
    }
}

/// The usual scratch tree: three folders and two files at the top.
pub fn sample(root: &Path) {
    tree(
        root,
        &[
            "alpha/one.txt",
            "alpha/two.txt",
            "alpha/inner/deep.txt",
            "beta/b.txt",
            "gamma/",
            "notes.md",
            "zeta.txt",
            ".hidden",
        ],
    );
}
