//! The key-driven harness: the app on a throwaway temp folder, keys in, the screen out, with no
//! terminal. The disk is real (the temp dir); the Mac-only parts of `Fs` are fakes that record
//! what they were asked (`Harness::host`). Tests never open apps or touch the real state or
//! settings file.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use files::app::App;
use files::fs::{Cloud, Entry, Fs, Hit, ListError, LocalFs, Meta};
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
    /// Cloud placeholders (online only): their rows and metadata say `dataless`.
    pub dataless: Mutex<HashSet<PathBuf>>,
    /// Cloud files whose content is here (Remove download applies).
    pub downloaded: Mutex<HashSet<PathBuf>>,
    /// Every file whose content was read, in order.
    pub reads: Mutex<Vec<PathBuf>>,
    /// Folders whose size takes this long to compute.
    pub slow_size: Mutex<HashMap<PathBuf, Duration>>,
    /// What the fake Spotlight has indexed; each query is recorded in `host` as `spotlight:<name>`.
    pub spotlight: Mutex<Vec<PathBuf>>,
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
        self.0.dataless.lock().unwrap().remove(path);
        self.0.downloaded.lock().unwrap().insert(path.to_path_buf());
        Ok(())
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
    // Not tempdir()'s default `.tmp…`: a dot name is hidden in its own parent column.
    let dir = tempfile::Builder::new().prefix("files-test").tempdir().unwrap();
    let state_dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    make(&root);
    let fakes = Arc::new(Fakes::default());
    fake(&fakes);
    let state = state_dir.path().join("state.json");
    let settings = state_dir.path().join("settings.toml");
    let app = App::new(Arc::new(FakeFs(fakes.clone())), &root.join(start), state.clone(), settings.clone());
    let mut h = Harness { app, root, fakes, state, settings, _dirs: (dir, state_dir) };
    h.app.wait();
    h
}

impl Harness {
    /// The same scratch tree and state file, opened afresh: a restart.
    pub fn restart(self, start: &str) -> Harness {
        let Harness { mut app, root, fakes, state, settings, _dirs } = self;
        app.save_state().unwrap();
        let app = App::new(Arc::new(FakeFs(fakes.clone())), &root.join(start), state.clone(), settings.clone());
        let mut h = Harness { app, root, fakes, state, settings, _dirs };
        h.app.wait();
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
