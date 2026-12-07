//! App state and key handling, independent of the terminal so tests drive it with keys and read
//! the screen (`tests/common`). Drawing lives in `ui.rs`, the terminal loop in `tui.rs`, the Enter
//! menu and the key bar in `menu.rs`, the keys in `actions.rs`.
//!
//! Listing never runs on the UI thread: `request` hands a folder to a thread, which lists, hides
//! and sorts it, and `poll` takes the result. Until a folder's first listing lands its column says
//! "loading"; a folder listed before keeps showing that listing while the new one comes.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::KeyEvent;

use crate::actions::{self, Action};
use crate::fs::{Cloud, Entry, Fs, ListError};
use crate::menu::MenuView;
use crate::preview::{self, Look};
use crate::state::{State, tilde};

pub enum Listing {
    Loading,
    Ready(Vec<Entry>),
    Failed(ListError),
}

pub enum Overlay {
    Menu(MenuView),
    Help { scroll: usize },
}

type Listed = (PathBuf, Result<Vec<Entry>, ListError>);

/// What the background threads send back.
enum Done {
    Listed(Listed),
    /// The highlighted item's metadata and preview (`preview::look`).
    Looked(PathBuf, Look),
    /// A folder's total size, for info.
    Sized(PathBuf, u64),
    /// A download or remove-download finished: the item to look at afresh, and what to say.
    Fetched(PathBuf, String),
}

/// How often the open folder is checked for having vanished (live refresh replaces this).
const GONE_CHECK: Duration = Duration::from_secs(1);

pub struct App {
    pub fs: Arc<dyn Fs>,
    pub cwd: PathBuf,
    listings: HashMap<PathBuf, Listing>,
    in_flight: HashSet<PathBuf>,
    /// The highlighted row per folder: its name, and its index for when the name has gone.
    marks: HashMap<PathBuf, (String, usize)>,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    pub overlay: Option<Overlay>,
    pub message: Option<String>,
    pub quit: bool,
    pub state: State,
    state_path: PathBuf,
    /// Rows in the current column, set by drawing; half a page is half of it.
    pub rows: usize,
    /// The first row shown per folder, kept by drawing so the view scrolls only at its edges.
    pub offsets: HashMap<PathBuf, usize>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    last_check: Instant,
    /// `i`: the preview column shows info instead.
    pub info: bool,
    looks: HashMap<PathBuf, Look>,
    looking: HashSet<PathBuf>,
    sizes: HashMap<PathBuf, u64>,
    sizing: HashSet<PathBuf>,
    /// Downloads and remove-downloads running.
    fetching: usize,
}

impl App {
    /// Opens on `start`: a folder, a file (its folder, with it highlighted), or a missing path's
    /// nearest existing parent.
    pub fn new(fs: Arc<dyn Fs>, start: &Path, state_path: PathBuf) -> App {
        let (tx, rx) = channel();
        let state = State::load_from(&state_path);
        let mut app = App {
            fs,
            cwd: PathBuf::from("/"),
            listings: HashMap::new(),
            in_flight: HashSet::new(),
            marks: HashMap::new(),
            back: vec![],
            forward: vec![],
            overlay: None,
            message: None,
            quit: false,
            state,
            state_path,
            rows: 20,
            offsets: HashMap::new(),
            tx,
            rx,
            last_check: Instant::now(),
            info: false,
            looks: HashMap::new(),
            looking: HashSet::new(),
            sizes: HashMap::new(),
            sizing: HashSet::new(),
            fetching: 0,
        };
        let mut dir = start.to_path_buf();
        if !app.fs.is_dir(&dir) {
            if let (Some(parent), Some(name)) = (dir.parent(), dir.file_name())
                && dir.exists()
            {
                app.marks.insert(parent.to_path_buf(), (name.to_string_lossy().into_owned(), 0));
            }
            dir = app.nearest_dir(&dir);
        }
        app.go(dir);
        app
    }

    pub fn save_state(&mut self) -> anyhow::Result<()> {
        self.state.last_dir = Some(self.cwd.clone());
        self.state.save_to(&self.state_path)
    }

    // ---- listings ----

    /// Lists `dir` on a thread, unless it is already being listed.
    pub fn request(&mut self, dir: &Path) {
        if !self.in_flight.insert(dir.to_path_buf()) {
            return;
        }
        self.listings.entry(dir.to_path_buf()).or_insert(Listing::Loading);
        let (fs, tx, dir) = (self.fs.clone(), self.tx.clone(), dir.to_path_buf());
        std::thread::spawn(move || {
            let listed = fs.list(&dir).map(prepare);
            let _ = tx.send(Done::Listed((dir, listed)));
        });
    }

    fn accept(&mut self, (dir, listed): Listed) {
        self.in_flight.remove(&dir);
        let gone = matches!(listed, Err(ListError::Gone));
        self.listings.insert(dir.clone(), listed.map_or_else(Listing::Failed, Listing::Ready));
        if dir == self.cwd {
            if gone {
                self.fall_back();
            } else {
                self.request_preview();
            }
        }
    }

    fn done(&mut self, d: Done) {
        match d {
            Done::Listed(l) => self.accept(l),
            Done::Looked(p, look) => {
                self.looking.remove(&p);
                self.looks.insert(p, look);
            }
            Done::Sized(p, n) => {
                self.sizing.remove(&p);
                self.sizes.insert(p, n);
            }
            Done::Fetched(p, said) => {
                self.fetching -= 1;
                self.message = Some(said);
                self.looks.remove(&p);
                if let Some(dir) = p.parent() {
                    self.request(dir);
                }
                self.request_preview();
            }
        }
    }

    /// Takes finished background work without waiting. True when anything changed.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok(d) = self.rx.try_recv() {
            self.done(d);
            any = true;
        }
        any
    }

    fn busy(&self) -> bool {
        !(self.in_flight.is_empty() && self.looking.is_empty() && self.sizing.is_empty() && self.fetching == 0)
    }

    /// Waits for all background work in flight (tests, and nothing else).
    pub fn wait(&mut self) {
        while self.busy() {
            match self.rx.recv_timeout(Duration::from_secs(10)) {
                Ok(d) => self.done(d),
                Err(RecvTimeoutError::Timeout) => panic!("listing still running after 10 s"),
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }

    /// Runs between keys: notices that the open folder has vanished.
    pub fn tick(&mut self) {
        if self.last_check.elapsed() >= GONE_CHECK {
            self.check_gone();
        }
    }

    pub fn check_gone(&mut self) {
        self.last_check = Instant::now();
        if !self.fs.is_dir(&self.cwd) {
            self.fall_back();
        }
    }

    pub fn listing(&self, dir: &Path) -> Option<&Listing> {
        self.listings.get(dir)
    }

    pub fn entries(&self, dir: &Path) -> &[Entry] {
        match self.listings.get(dir) {
            Some(Listing::Ready(v)) => v,
            _ => &[],
        }
    }

    // ---- where the cursor is ----

    /// The highlighted row of a folder: its remembered name, else the remembered index, clamped.
    pub fn cursor_in(&self, dir: &Path) -> usize {
        let entries = self.entries(dir);
        match self.marks.get(dir) {
            Some((name, i)) => {
                entries.iter().position(|e| &e.name == name).unwrap_or((*i).min(entries.len().saturating_sub(1)))
            }
            None => 0,
        }
    }

    pub fn cursor(&self) -> usize {
        self.cursor_in(&self.cwd)
    }

    pub fn selected(&self) -> Option<&Entry> {
        self.entries(&self.cwd).get(self.cursor())
    }

    pub fn selected_path(&self) -> Option<PathBuf> {
        self.selected().map(|e| self.cwd.join(&e.name))
    }

    /// The folder the preview column lists, when the highlighted row is one.
    pub fn preview_dir(&self) -> Option<PathBuf> {
        self.selected().filter(|e| e.is_dir()).map(|e| self.cwd.join(&e.name))
    }

    fn set_cursor(&mut self, i: usize) {
        let Some(e) = self.entries(&self.cwd).get(i) else { return };
        self.marks.insert(self.cwd.clone(), (e.name.clone(), i));
        self.request_preview();
    }

    /// The highlighted item's preview: a folder's listing, a file's look (metadata and first
    /// lines), and in info a folder's size. Each is fetched once, off the UI thread.
    fn request_preview(&mut self) {
        if let Some(d) = self.preview_dir()
            && !self.listings.contains_key(&d)
        {
            self.request(&d);
        }
        let Some(p) = self.selected_path() else { return };
        if !self.looks.contains_key(&p) && self.looking.insert(p.clone()) {
            let (fs, tx, p) = (self.fs.clone(), self.tx.clone(), p.clone());
            std::thread::spawn(move || {
                let look = preview::look(fs.as_ref(), &p);
                let _ = tx.send(Done::Looked(p, look));
            });
        }
        if self.info
            && self.selected().is_some_and(|e| e.is_dir() && !e.dataless)
            && !self.sizes.contains_key(&p)
            && self.sizing.insert(p.clone())
        {
            let (fs, tx) = (self.fs.clone(), self.tx.clone());
            std::thread::spawn(move || {
                let n = fs.dir_size(&p);
                let _ = tx.send(Done::Sized(p, n));
            });
        }
    }

    /// The highlighted item's look, once it has landed.
    pub fn look(&self) -> Option<&Look> {
        self.selected_path().and_then(|p| self.looks.get(&p))
    }

    /// A folder's total size, once computed.
    pub fn dir_size(&self, p: &Path) -> Option<u64> {
        self.sizes.get(p).copied()
    }

    /// An item's cloud state as far as known: its look, else its row's flag.
    pub fn cloud(&self, p: &Path) -> Cloud {
        if let Some(Look { meta: Ok(m), .. }) = self.looks.get(p) {
            return m.cloud;
        }
        let dataless = p.parent() == Some(self.cwd.as_path())
            && self
                .entries(&self.cwd)
                .iter()
                .any(|e| e.dataless && Some(e.name.as_str()) == p.file_name().and_then(|n| n.to_str()));
        if dataless { Cloud::Placeholder } else { Cloud::Local }
    }

    /// Download or Remove download, off the UI thread; the item is looked at afresh after.
    fn fetch(&mut self, path: &Path, download: bool) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.message = Some(if download {
            format!("Downloading {name}…")
        } else {
            format!("Removing the download of {name}…")
        });
        self.fetching += 1;
        let (fs, tx, p) = (self.fs.clone(), self.tx.clone(), path.to_path_buf());
        std::thread::spawn(move || {
            let said = match (download, if download { fs.download(&p) } else { fs.evict(&p) }) {
                (true, Ok(())) => format!("Downloaded {name}"),
                (false, Ok(())) => format!("Removed the download of {name}: it is online only"),
                (true, Err(e)) => format!("{name} didn't download: {e:#}"),
                (false, Err(e)) => format!("{name}: remove download failed: {e:#}"),
            };
            let _ = tx.send(Done::Fetched(p, said));
        });
    }

    // ---- moving between folders ----

    /// Shows `dir`, listing it and its parent afresh.
    fn go(&mut self, dir: PathBuf) {
        self.cwd = dir;
        let cwd = self.cwd.clone();
        self.request(&cwd);
        if let Some(p) = cwd.parent() {
            if let Some(name) = cwd.file_name() {
                self.marks.insert(p.to_path_buf(), (name.to_string_lossy().into_owned(), 0));
            }
            self.request(p);
        }
        self.request_preview();
    }

    /// Goes somewhere new: history remembers where you were.
    pub fn visit(&mut self, dir: PathBuf) {
        if dir == self.cwd {
            return;
        }
        self.back.push(self.cwd.clone());
        self.forward.clear();
        self.go(dir);
    }

    fn nearest_dir(&self, p: &Path) -> PathBuf {
        p.ancestors().find(|a| self.fs.is_dir(a)).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/"))
    }

    /// The open folder has vanished: show its nearest existing parent.
    fn fall_back(&mut self) {
        let gone = self.cwd.clone();
        let to = self.nearest_dir(&gone);
        if to == gone {
            return;
        }
        self.listings.remove(&gone);
        let name = gone.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.message = Some(format!("{name} is gone: showing its nearest parent"));
        self.go(to);
    }

    pub fn can_go_up(&self) -> bool {
        self.cwd.parent().is_some()
    }
    pub fn has_back(&self) -> bool {
        !self.back.is_empty()
    }
    pub fn has_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    fn up(&mut self) {
        if let Some(p) = self.cwd.parent().map(Path::to_path_buf) {
            // `go` marks the folder we came from in the parent.
            self.visit(p);
        }
    }

    /// `l`: into the highlighted folder; a symlink is followed to its target folder.
    fn enter(&mut self) {
        let Some(e) = self.selected().cloned() else { return };
        if !e.is_dir() {
            return;
        }
        let path = self.cwd.join(&e.name);
        let to = if e.link {
            match self.fs.resolve(&path) {
                Ok(t) => t,
                Err(err) => {
                    self.message = Some(format!("{}: {err}", e.name));
                    return;
                }
            }
        } else {
            path
        };
        self.visit(to);
    }

    fn history(&mut self, back: bool) {
        let (from, to) = if back { (&mut self.back, &mut self.forward) } else { (&mut self.forward, &mut self.back) };
        if let Some(dir) = from.pop() {
            to.push(self.cwd.clone());
            self.go(dir);
        }
    }

    // ---- keys ----

    pub fn handle_key(&mut self, k: KeyEvent) {
        self.message = None;
        match self.overlay.take() {
            Some(Overlay::Menu(m)) => return self.menu_key(m, k),
            Some(Overlay::Help { scroll }) => return self.help_key(scroll, k),
            None => {}
        }
        if let Some(a) = actions::lookup(k) {
            self.run(a);
        }
    }

    fn help_key(&mut self, scroll: usize, k: KeyEvent) {
        let max = actions::help_lines().len().saturating_sub(1);
        let scroll = match actions::lookup(k) {
            Some(Action::Help | Action::Cancel) => return,
            Some(Action::Quit) => {
                self.quit = true;
                return;
            }
            Some(Action::Down) => (scroll + 1).min(max),
            Some(Action::Up) => scroll.saturating_sub(1),
            Some(Action::Top) => 0,
            Some(Action::Bottom) => max,
            _ => scroll,
        };
        self.overlay = Some(Overlay::Help { scroll });
    }

    pub fn run(&mut self, a: Action) {
        use Action::*;
        let n = self.entries(&self.cwd).len();
        let c = self.cursor();
        let half = (self.rows / 2).max(1);
        match a {
            Up => self.set_cursor(c.saturating_sub(1)),
            Down => self.set_cursor((c + 1).min(n.saturating_sub(1))),
            Top => self.set_cursor(0),
            Bottom => self.set_cursor(n.saturating_sub(1)),
            HalfDown => self.set_cursor((c + half).min(n.saturating_sub(1))),
            HalfUp => self.set_cursor(c.saturating_sub(half)),
            Parent => self.up(),
            Enter => self.enter(),
            HistoryBack => self.history(true),
            HistoryForward => self.history(false),
            Menu => self.open_menu(),
            OpenDefault | Reveal | OpenWith | QuickLook | Download | RemoveDownload => {
                let target = self.selected_path().unwrap_or_else(|| self.cwd.clone());
                self.run_on(a, &target);
            }
            Info => {
                self.info = !self.info;
                self.request_preview();
            }
            Cancel => {}
            ToggleKeys => {
                self.state.show_keys = !self.state.show_keys;
                let _ = self.state.save_to(&self.state_path);
            }
            Help => self.overlay = Some(Overlay::Help { scroll: 0 }),
            Quit => self.quit = true,
        }
    }

    /// An item verb on a path (the highlighted row, the folder itself, or the menu's item).
    pub(crate) fn run_on(&mut self, a: Action, path: &Path) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| tilde(path));
        let (result, done) = match a {
            Action::OpenDefault => (self.fs.open(path), format!("Opened {name}")),
            Action::Reveal => (self.fs.reveal(path), format!("Revealed {name} in Finder")),
            Action::OpenWith => (self.fs.open_with(path), format!("Open {name} with…")),
            Action::QuickLook => (self.fs.quick_look(path), format!("Quick Look: {name}")),
            Action::Download | Action::RemoveDownload => return self.fetch(path, a == Action::Download),
            _ => return,
        };
        self.message = Some(match result {
            Ok(()) => done,
            Err(e) => format!("{name}: {e:#}"),
        });
    }
}

/// A listing as the columns show it: dotfiles hidden, folders first, then by name.
fn prepare(mut v: Vec<Entry>) -> Vec<Entry> {
    v.retain(|e| !e.name.starts_with('.'));
    v.sort_by_cached_key(|e| (!e.is_dir(), e.name.to_lowercase()));
    v
}
