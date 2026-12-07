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
use crate::clipboard::Clip;
use crate::fs::{Entry, Fs, ListError};
use crate::jobs::{Jobs, Outcome};
use crate::menu::MenuView;
use crate::selection::Selection;
use crate::state::{State, tilde};

pub enum Listing {
    Loading,
    Ready(Vec<Entry>),
    Failed(ListError),
}

pub enum Overlay {
    Menu(MenuView),
    Help {
        scroll: usize,
    },
    /// `T`: the running jobs; Enter cancels the highlighted one.
    Jobs {
        sel: usize,
    },
}

type Listed = (PathBuf, Result<Vec<Entry>, ListError>);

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
    pub selection: Selection,
    pub clipboard: Option<Clip>,
    /// Copies and moves in the background: the only way the app reaches them.
    pub jobs: Jobs,
    pub quit: bool,
    pub state: State,
    state_path: PathBuf,
    /// Rows in the current column, set by drawing; half a page is half of it.
    pub rows: usize,
    /// The first row shown per folder, kept by drawing so the view scrolls only at its edges.
    pub offsets: HashMap<PathBuf, usize>,
    tx: Sender<Listed>,
    rx: Receiver<Listed>,
    last_check: Instant,
}

impl App {
    /// Opens on `start`: a folder, a file (its folder, with it highlighted), or a missing path's
    /// nearest existing parent.
    pub fn new(fs: Arc<dyn Fs>, start: &Path, state_path: PathBuf) -> App {
        let (tx, rx) = channel();
        let state = State::load_from(&state_path);
        let journal = state_path.parent().unwrap_or(Path::new("/")).join("temp-names");
        let mut app = App {
            jobs: Jobs::new(fs.clone(), journal),
            fs,
            cwd: PathBuf::from("/"),
            listings: HashMap::new(),
            in_flight: HashSet::new(),
            marks: HashMap::new(),
            back: vec![],
            forward: vec![],
            overlay: None,
            message: None,
            selection: Selection::default(),
            clipboard: None,
            quit: false,
            state,
            state_path,
            rows: 20,
            offsets: HashMap::new(),
            tx,
            rx,
            last_check: Instant::now(),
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
            let _ = tx.send((dir, listed));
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

    /// Takes finished listings and job reports without waiting. True when anything changed.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok(l) = self.rx.try_recv() {
            self.accept(l);
            any = true;
        }
        for o in self.jobs.poll() {
            self.job_done(o);
        }
        any
    }

    /// A job finished: say so, and list the folders it changed afresh.
    fn job_done(&mut self, o: Outcome) {
        if o.message.is_some() {
            self.message = o.message;
        }
        for d in o.touched {
            if self.listings.contains_key(&d) {
                self.in_flight.remove(&d);
                self.request(&d);
            }
        }
    }

    /// Waits for every job, then the listings they refreshed (tests, and nothing else).
    pub fn wait_jobs(&mut self) {
        for o in self.jobs.wait() {
            self.job_done(o);
        }
        self.wait();
    }

    /// Waits for every listing in flight (tests, and nothing else).
    pub fn wait(&mut self) {
        while !self.in_flight.is_empty() {
            match self.rx.recv_timeout(Duration::from_secs(10)) {
                Ok(l) => self.accept(l),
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

    /// Highlights row `i`, clamped to the listing.
    pub(crate) fn move_to(&mut self, i: usize) {
        let n = self.entries(&self.cwd).len();
        self.set_cursor(i.min(n.saturating_sub(1)));
    }

    fn request_preview(&mut self) {
        if let Some(d) = self.preview_dir()
            && !self.listings.contains_key(&d)
        {
            self.request(&d);
        }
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
            Some(Overlay::Jobs { sel }) => return self.jobs_key(sel, k),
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
            OpenDefault | Reveal | OpenWith | QuickLook => {
                let target = self.selected_path().unwrap_or_else(|| self.cwd.clone());
                self.run_on(a, &target);
            }
            Cancel => self.peel(),
            Select => self.select_toggle(),
            SelectRange => self.select_range(),
            SelectDown => self.select_move(true),
            SelectUp => self.select_move(false),
            SelectAll => self.select_all(false),
            InvertSelection => self.select_all(true),
            Copy => self.clip(false),
            Cut => self.clip(true),
            Paste => self.paste(false),
            PasteInto => self.paste(true),
            CopyPath => self.copy_path(),
            Jobs => self.overlay = Some(Overlay::Jobs { sel: 0 }),
            ToggleKeys => {
                self.state.show_keys = !self.state.show_keys;
                let _ = self.state.save_to(&self.state_path);
            }
            Help => self.overlay = Some(Overlay::Help { scroll: 0 }),
            Quit => self.quit = true,
        }
    }

    /// `esc` outside an overlay: clear the selection, else the clipboard. One layer per press.
    fn peel(&mut self) {
        if !self.selection.is_empty() {
            self.selection.clear();
        } else {
            self.clipboard = None;
        }
    }

    fn jobs_key(&mut self, sel: usize, k: KeyEvent) {
        let ids: Vec<_> = self.jobs.running().map(|j| j.id).collect();
        let max = ids.len().saturating_sub(1);
        let sel = match actions::lookup(k) {
            Some(Action::Jobs | Action::Cancel | Action::Parent) => return,
            Some(Action::Quit) => {
                self.quit = true;
                return;
            }
            Some(Action::Menu) => {
                if let Some(id) = ids.get(sel.min(max)) {
                    self.jobs.cancel(*id);
                    self.message = Some("Cancelling…".into());
                }
                return;
            }
            Some(Action::Down) => (sel + 1).min(max),
            Some(Action::Up) => sel.saturating_sub(1),
            _ => sel,
        };
        self.overlay = Some(Overlay::Jobs { sel });
    }

    /// An item verb on a path (the highlighted row, the folder itself, or the menu's item).
    pub(crate) fn run_on(&mut self, a: Action, path: &Path) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| tilde(path));
        let (result, done) = match a {
            Action::OpenDefault => (self.fs.open(path), format!("Opened {name}")),
            Action::Reveal => (self.fs.reveal(path), format!("Revealed {name} in Finder")),
            Action::OpenWith => (self.fs.open_with(path), format!("Open {name} with…")),
            Action::QuickLook => (self.fs.quick_look(path), format!("Quick Look: {name}")),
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
