//! App state and key handling, independent of the terminal so tests drive it with keys and read
//! the screen (`tests/common`). Drawing lives in `ui.rs`, the terminal loop in `tui.rs`, the Enter
//! menu and the key bar in `menu.rs`, the settings page's keys in `settings.rs`, the filter's in
//! `listing.rs`, the keys themselves in `actions.rs`.
//!
//! Listing never runs on the UI thread: `request` hands a folder to a thread, which lists, hides
//! and sorts it, and `poll` takes the result. Until a folder's first listing lands its column says
//! "loading"; a folder listed before keeps showing that listing while the new one comes.
//!
//! The visible folders (parent, current, previewed) are watched (`Fs::watch`, re-targeted by
//! `retarget` as you move): a change lists its folder again and drops the changed path's cached
//! look and the sizes of the folders holding it. `R` does the same for everything shown.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use tui_story::ratatui::crossterm::event::KeyEvent;

use crate::actions::{self, ACTIONS, Action};
use crate::clipboard::Clip;
use crate::find::{self, FindView, Found, Mode};
use crate::fs::{Change, Cloud, Entry, Fs, ListError, Watch};
use crate::jobs::{self, Answer, Jobs, Outcome, Resolution};
use crate::listing::{self, Sort};
use crate::menu::MenuView;
use crate::ops::{ConfirmView, ConflictView, PromptView, Question};
use crate::preview::{self, Look};
use crate::selection::Selection;
use crate::settings::{self, Settings, SettingsView};
use crate::state::{State, tilde};
use tui_story::help::Help;
use tui_story::keybar::KeyBar;
use tui_story::keys::{Exit, Universal};
use tui_story::list::{List, Step};
use tui_story::status::Status;
use tui_story::{Edit, Field};

pub enum Listing {
    Loading,
    Ready(Vec<Entry>),
    Failed(ListError),
}

pub enum Overlay {
    Menu(MenuView),
    Settings(SettingsView),
    /// `T`: the running jobs; Enter cancels the highlighted one.
    Jobs(List),
    Help(Help),
    Find(FindView),
    /// `D`'s "Move to the Trash?"
    Confirm(ConfirmView),
    /// Naming an item: `r`, `n`, New file.
    Prompt(PromptView),
    /// A paste met a taken name; the job waits for the answer.
    Conflict(ConflictView),
}

/// A listing thread's result: the folder, and its entries as read and as shown.
type Listed = (PathBuf, Result<(Raw, Shown), ListError>);
/// Entries as read; `true` once `Fs::stat` has filled their size and date.
type Raw = (bool, Vec<Entry>);
/// Entries as shown, with the sort and hidden setting the listing thread saw.
type Shown = (Sort, bool, Vec<Entry>);

/// What the background threads send back.
enum Done {
    Listed(Listed),
    /// The highlighted item's metadata and preview (`preview::look`).
    Looked(PathBuf, Look),
    /// A folder's total size, for info.
    Sized(PathBuf, u64),
    /// A download or remove-download finished: the item to look at afresh, and what to say.
    Fetched(PathBuf, String),
    /// A copy, move or other job's progress or result (`jobs.rs`).
    Job(jobs::Event),
    /// A find's results, for the search numbered so (`App::search`).
    Found(u64, Result<Vec<Found>, String>),
    /// A paste's name clash, from the job's thread (`ops.rs`).
    Conflict(Question),
    /// What the watch saw (`Fs::watch`).
    Changed(Change),
}

pub struct App {
    pub fs: Arc<dyn Fs>,
    pub cwd: PathBuf,
    /// What each folder shows: hidden files, the sort and (in the open folder) the filter applied.
    listings: HashMap<PathBuf, Listing>,
    /// Each folder's entries as read, so the sort, hidden and filter re-apply without re-listing.
    raw: HashMap<PathBuf, Raw>,
    in_flight: HashSet<PathBuf>,
    /// Folders that changed while being listed: listed again once that listing lands.
    stale: HashSet<PathBuf>,
    /// When each listing in flight began, and when each stale folder may list again: as long
    /// after its last listing landed as that listing took, so a huge folder that keeps changing
    /// (`$TMPDIR`, a busy Downloads) is listed at most half the time.
    started: HashMap<PathBuf, Instant>,
    due: HashMap<PathBuf, Instant>,
    /// The watch on the visible folders; the folders it was last pointed at, and those it says
    /// it covers.
    watch: Option<Box<dyn Watch>>,
    watched: Vec<PathBuf>,
    live: Vec<PathBuf>,
    /// The highlighted row per folder: its name, and its index for when the name has gone.
    marks: HashMap<PathBuf, (String, usize)>,
    back: Vec<PathBuf>,
    forward: Vec<PathBuf>,
    pub overlay: Option<Overlay>,
    /// The `/` filter on the open folder; `filtering` while it is being typed.
    pub filter: Field,
    pub filtering: bool,
    /// The status line's message (`tui_story::status`): until the next key or message.
    pub status: Status,
    /// Whether the key bar shows (`b`), kept in the state file.
    pub keybar: KeyBar,
    pub selection: Selection,
    pub clipboard: Option<Clip>,
    /// Copies and moves in the background: the only way the app reaches them.
    pub jobs: Jobs,
    pub quit: bool,
    pub state: State,
    state_path: PathBuf,
    pub settings: Settings,
    pub settings_path: PathBuf,
    /// Rows in the current column, set by drawing; half a page is half of it.
    pub rows: usize,
    /// The first row shown per folder, kept by drawing so the view scrolls only at its edges.
    pub offsets: HashMap<PathBuf, usize>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    /// `i`: the preview column shows info instead.
    pub info: bool,
    /// The items' looks and the folders' sizes, fetched off the UI thread.
    looks: Cache<Look>,
    sizes: Cache<u64>,
    /// Downloads and remove-downloads running.
    fetching: usize,
    /// The latest find (`App::search`): its number, its stop flag, and whether it is running.
    search_gen: u64,
    search_stop: Arc<AtomicBool>,
    searching: bool,
    /// Name clashes waiting for the conflict dialog, oldest first.
    pub(crate) questions: VecDeque<Question>,
    /// The file `e` asked to edit, until the terminal loop takes it.
    pub(crate) editing: Option<PathBuf>,
}

impl App {
    /// Opens on `start`: a folder, a file (its folder, with it highlighted), or a missing path's
    /// nearest existing parent.
    pub fn new(fs: Arc<dyn Fs>, start: &Path, state_path: PathBuf, settings_path: PathBuf) -> App {
        let (tx, rx) = channel();
        let state = State::load_from(&state_path);
        let journal = state_path.parent().unwrap_or(Path::new("/")).join("temp-names");
        let settings = Settings::load_from(&settings_path);
        let mut keybar = KeyBar::default();
        keybar.show(state.show_keys);
        let job_tx = tx.clone();
        let report: jobs::Report = Arc::new(move |e| {
            let _ = job_tx.send(Done::Job(e));
        });
        // A name clash waits, on its job's thread, for the conflict dialog's answer. If the app
        // has gone, nothing answers: skip.
        let ask_tx = tx.clone();
        let ask: jobs::Ask = Arc::new(move |item: &Path, taken: &Path| {
            let (reply, answer) = channel();
            let q = Question { item: item.to_path_buf(), taken: taken.to_path_buf(), reply };
            let sent = ask_tx.send(Done::Conflict(q)).is_ok();
            let skip = Answer::once(Resolution::Skip);
            if sent { answer.recv().unwrap_or(skip) } else { skip }
        });
        let mut app = App {
            jobs: Jobs::new(fs.clone(), journal, ask, report),
            fs,
            cwd: PathBuf::from("/"),
            listings: HashMap::new(),
            raw: HashMap::new(),
            in_flight: HashSet::new(),
            stale: HashSet::new(),
            started: HashMap::new(),
            due: HashMap::new(),
            watch: None,
            watched: vec![],
            live: vec![],
            marks: HashMap::new(),
            back: vec![],
            forward: vec![],
            overlay: None,
            filter: Field::default(),
            filtering: false,
            status: Status::default(),
            keybar,
            selection: Selection::default(),
            clipboard: None,
            quit: false,
            state,
            state_path,
            settings,
            settings_path,
            rows: 20,
            offsets: HashMap::new(),
            tx,
            rx,
            info: false,
            looks: Cache::default(),
            sizes: Cache::default(),
            fetching: 0,
            search_gen: 0,
            search_stop: Arc::new(AtomicBool::new(false)),
            searching: false,
            questions: VecDeque::new(),
            editing: None,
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
        let watch_tx = app.tx.clone();
        match app.fs.watch(Arc::new(move |c| {
            let _ = watch_tx.send(Done::Changed(c));
        })) {
            Ok(w) => app.watch = Some(w),
            Err(e) => app.status.info(format!("Live refresh is off ({e:#}): R refreshes")),
        }
        app.go(dir);
        app.retarget();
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
        self.due.remove(dir);
        self.started.insert(dir.to_path_buf(), Instant::now());
        self.listings.entry(dir.to_path_buf()).or_insert(Listing::Loading);
        let (fs, tx, dir) = (self.fs.clone(), self.tx.clone(), dir.to_path_buf());
        let (sort, hidden) = (self.state.sort, self.state.show_hidden);
        std::thread::spawn(move || {
            let listed = fs.list(&dir).map(|mut raw| {
                if sort.needs_stat() {
                    for e in &mut raw {
                        if let Some(s) = fs.stat(&dir.join(&e.name)) {
                            (e.size, e.modified) = (s.size, s.modified);
                        }
                    }
                }
                let shown = listing::prepare(raw.clone(), sort, hidden);
                ((sort.needs_stat(), raw), (sort, hidden, shown))
            });
            let _ = tx.send(Done::Listed((dir, listed)));
        });
    }

    fn accept(&mut self, (dir, listed): Listed) {
        self.in_flight.remove(&dir);
        let took = self.started.remove(&dir).map(|t| t.elapsed()).unwrap_or_default();
        if self.stale.remove(&dir) {
            self.due.insert(dir.clone(), Instant::now() + took);
        }
        let gone = matches!(listed, Err(ListError::Gone));
        match listed {
            Ok((raw, (sort, hidden, shown))) => {
                let stale = self.state.sort.needs_stat() && !raw.0;
                self.raw.insert(dir.clone(), raw);
                if stale {
                    // Listed before the sort needed sizes and dates: list again, with them.
                    self.request(&dir);
                }
                if (sort, hidden) == (self.state.sort, self.state.show_hidden) && !self.filtered(&dir) {
                    self.listings.insert(dir.clone(), Listing::Ready(shown));
                } else {
                    self.reshow(&dir);
                }
            }
            Err(e) => {
                self.raw.remove(&dir);
                self.listings.insert(dir.clone(), Listing::Failed(e));
            }
        }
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
                if !self.looks.land(p, look) {
                    self.request_preview();
                }
            }
            Done::Sized(p, n) => {
                if !self.sizes.land(p, n) {
                    self.request_preview();
                }
            }
            Done::Found(n, found) if n == self.search_gen => {
                self.searching = false;
                if let Some(Overlay::Find(v)) = &mut self.overlay {
                    v.searching = false;
                    v.list = List::new(found.as_ref().map_or(0, Vec::len));
                    v.results = Some(found);
                }
            }
            Done::Found(..) => {}
            Done::Fetched(p, said) => {
                self.fetching -= 1;
                self.status.info(said);
                self.looks.forget(&p);
                if let Some(dir) = p.parent() {
                    self.request(dir);
                }
                self.request_preview();
            }
            Done::Job(e) => {
                if let Some(o) = self.jobs.accept(e) {
                    self.job_done(o);
                }
            }
            Done::Conflict(q) => {
                self.questions.push_back(q);
                self.ask_next();
            }
            Done::Changed(Change::Paths(paths)) => self.changed(&paths),
            Done::Changed(Change::Watching(now)) => self.now_watching(now),
            Done::Changed(Change::Lost) => self.refresh(),
        }
    }

    /// The folders on screen: the parent, the current folder and the previewed folder.
    fn visible(&self) -> Vec<PathBuf> {
        self.cwd
            .parent()
            .map(Path::to_path_buf)
            .into_iter()
            .chain([self.cwd.clone()])
            .chain(self.preview_dir())
            .collect()
    }

    /// Points the watch at the visible folders, when they have changed.
    fn retarget(&mut self) {
        let visible = self.visible();
        if visible != self.watched
            && let Some(w) = &mut self.watch
        {
            w.set(&visible);
            self.watched = visible;
        }
    }

    /// The watch saw `paths` change: their folders, where shown, list again; their cached looks
    /// and the sizes of the folders holding them are dropped.
    fn changed(&mut self, paths: &[PathBuf]) {
        for p in paths {
            self.looks.drop_where(|q| q == p);
            self.sizes.drop_where(|d| p.starts_with(d));
            for dir in [Some(p.as_path()), p.parent()].into_iter().flatten() {
                if self.watched.iter().any(|w| w == dir) {
                    self.list_again(dir);
                }
            }
        }
        self.request_preview();
    }

    /// Whether the watch covers every visible folder (tests, and nothing else).
    pub fn watching(&self) -> bool {
        self.watch.is_some() && self.live == self.visible()
    }

    /// The watch covers `now`. Those it began on only now changed unseen since they were listed
    /// and looked at, so they list again and their items are looked at afresh.
    fn now_watching(&mut self, now: Vec<PathBuf>) {
        let dirs: Vec<PathBuf> = now.iter().filter(|d| !self.live.contains(d)).cloned().collect();
        self.live = now;
        let within = |p: &Path| dirs.iter().any(|d| p == d || p.parent() == Some(d));
        self.looks.drop_where(within);
        self.sizes.drop_where(within);
        for d in &dirs {
            self.list_again(d);
        }
        self.request_preview();
    }

    /// `R`: lists every visible folder again, and looks at the highlighted item afresh.
    fn refresh(&mut self) {
        self.looks.drop_where(|_| true);
        self.sizes.drop_where(|_| true);
        for d in self.visible() {
            self.due.remove(&d);
            self.list_again(&d);
        }
        self.request_preview();
    }

    /// Lists a shown folder again: now, or once the listing in flight lands and its wait
    /// (`due`) is over, so a burst of changes costs one listing more.
    fn list_again(&mut self, dir: &Path) {
        if !self.listings.contains_key(dir) || self.due.contains_key(dir) {
            return;
        }
        if self.in_flight.contains(dir) {
            self.stale.insert(dir.to_path_buf());
        } else {
            self.request(dir);
        }
    }

    /// Lists `dir` afresh, if it is shown.
    pub(crate) fn relist(&mut self, dir: &Path) {
        if self.listings.contains_key(dir) {
            self.in_flight.remove(dir);
            self.request(dir);
        }
    }

    /// Highlights `name` in `dir`, now or once its listing lands.
    pub(crate) fn mark(&mut self, dir: &Path, name: &str) {
        let i = self.marks.get(dir).map(|m| m.1).unwrap_or(0);
        self.marks.insert(dir.to_path_buf(), (name.to_string(), i));
    }

    /// Drops an item's cached look, so it is looked at afresh.
    pub(crate) fn forget_look(&mut self, p: &Path) {
        self.looks.forget(p);
        self.request_preview();
    }

    /// Takes finished background work without waiting. True when anything changed.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        let now = Instant::now();
        let ready: Vec<PathBuf> = self.due.iter().filter(|(_, t)| **t <= now).map(|(d, _)| d.clone()).collect();
        for d in ready {
            self.due.remove(&d);
            if self.listings.contains_key(&d) {
                self.request(&d);
                any = true;
            }
        }
        while let Ok(d) = self.rx.try_recv() {
            self.done(d);
            any = true;
        }
        // Once per poll, not per message: a burst of changes is thousands of messages.
        self.retarget();
        any
    }

    /// A job finished: say so, and list the folders it changed afresh.
    fn job_done(&mut self, o: Outcome) {
        if let Some(m) = o.message {
            self.status.info(m);
        }
        for d in o.touched {
            self.relist(&d);
        }
    }

    /// Listings, previews, sizes and downloads in flight. Jobs are not counted: they run across
    /// keys (`wait_jobs` waits for them too).
    fn busy(&self) -> bool {
        !(self.in_flight.is_empty()
            && self.looks.in_flight.is_empty()
            && self.sizes.in_flight.is_empty()
            && self.fetching == 0
            && !self.searching)
    }

    /// Waits for all background work in flight (tests, and nothing else).
    pub fn wait(&mut self) {
        self.wait_until("background work", |a| !a.busy());
    }

    /// Waits for every job too, and the listings they refreshed (tests, and nothing else).
    pub fn wait_jobs(&mut self) {
        self.wait_until("background work and jobs", |a| !a.busy() && a.jobs.idle());
    }

    /// Takes background results until `done` holds; panics, naming `what` and what is still
    /// running, after 10 s without a result.
    fn wait_until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        while !done(self) {
            match self.rx.recv_timeout(Duration::from_secs(10)) {
                Ok(d) => {
                    self.done(d);
                    self.retarget();
                }
                Err(RecvTimeoutError::Timeout) => panic!(
                    "still waiting for {what} after 10 s: listing {:?}, looking at {:?}, sizing {:?}, \
                     {} downloads, find running {}, jobs idle {}",
                    self.in_flight,
                    self.looks.in_flight,
                    self.sizes.in_flight,
                    self.fetching,
                    self.searching,
                    self.jobs.idle()
                ),
                Err(RecvTimeoutError::Disconnected) => return,
            }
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

    // ---- what the listing shows: sort, hidden, filter ----

    /// Whether the filter narrows `dir` (only ever the open folder).
    fn filtered(&self, dir: &Path) -> bool {
        !self.filter.is_empty() && dir == self.cwd
    }

    /// Re-applies the sort, hidden files and the filter to a folder already read. Runs on the UI
    /// thread, but only on a key that changes them: a sort, not a listing.
    pub(crate) fn reshow(&mut self, dir: &Path) {
        let Some((_, raw)) = self.raw.get(dir) else { return };
        let mut v = listing::prepare(raw.clone(), self.state.sort, self.state.show_hidden);
        if self.filtered(dir) {
            v.retain(|e| listing::matches(&e.name, self.filter.as_str()));
        }
        self.listings.insert(dir.to_path_buf(), Listing::Ready(v));
    }

    fn reshow_all(&mut self) {
        let dirs: Vec<PathBuf> = self.raw.keys().cloned().collect();
        for d in dirs {
            self.reshow(&d);
        }
        self.request_preview();
    }

    /// `t`: the next sort, for every folder, remembered.
    fn cycle_sort(&mut self) {
        self.state.sort = self.state.sort.next();
        self.reshow_all();
        if self.state.sort.needs_stat() {
            // Sizes and dates are read on the listing thread: folders listed without them list
            // again, keeping their rows on screen until then.
            let bare: Vec<PathBuf> = self.raw.iter().filter(|(_, (stat, _))| !stat).map(|(d, _)| d.clone()).collect();
            for d in bare {
                self.request(&d);
            }
        }
        let _ = self.state.save_to(&self.state_path);
        self.status.info(format!("Sorted by {}", self.state.sort.label()));
    }

    /// `.`: hidden files on or off, everywhere, remembered.
    fn toggle_hidden(&mut self) {
        self.state.show_hidden = !self.state.show_hidden;
        self.reshow_all();
        let _ = self.state.save_to(&self.state_path);
        self.status.info(if self.state.show_hidden { "Hidden files shown" } else { "Hidden files hidden" });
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

    /// The folder the preview column lists, when the highlighted row is one. An online-only
    /// folder is not: listing it is a read (ADR `2026-12-07_cloud-placeholders-never-read`), so
    /// its look says it is online only instead.
    pub fn preview_dir(&self) -> Option<PathBuf> {
        self.selected().filter(|e| e.is_dir() && !e.dataless).map(|e| self.cwd.join(&e.name))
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

    /// The highlighted item's preview: a folder's listing, a file's look (metadata and first
    /// lines), and in info a folder's size. Each is fetched once, off the UI thread.
    pub(crate) fn request_preview(&mut self) {
        if let Some(d) = self.preview_dir()
            && !self.listings.contains_key(&d)
        {
            self.request(&d);
        }
        let Some(p) = self.selected_path() else { return };
        if self.looks.start(&p) {
            let (fs, tx, p) = (self.fs.clone(), self.tx.clone(), p.clone());
            std::thread::spawn(move || {
                let look = preview::look(fs.as_ref(), &p);
                let _ = tx.send(Done::Looked(p, look));
            });
        }
        if self.info && self.selected().is_some_and(|e| e.is_dir() && !e.dataless) && self.sizes.start(&p) {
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
        self.status.info(if download {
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
        if dir != self.cwd {
            self.clear_filter();
        }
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
    /// A find's result: its folder, with it highlighted (hidden files shown for a dotfile, the
    /// filter dropped so it can't hide it).
    pub(crate) fn jump_to(&mut self, path: &Path) {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return };
        let name = name.to_string_lossy().into_owned();
        if name.starts_with('.') && !self.state.show_hidden {
            self.toggle_hidden();
        }
        self.clear_filter();
        self.marks.insert(parent.to_path_buf(), (name, 0));
        if parent == self.cwd {
            self.request_preview();
        } else {
            self.visit(parent.to_path_buf());
        }
    }

    /// Runs `v`'s search off the UI thread, stopping any still running; `Done::Found` brings
    /// the results.
    pub(crate) fn search(&mut self, v: &mut FindView) {
        self.search_stop.store(true, Ordering::Relaxed);
        self.search_stop = Arc::new(AtomicBool::new(false));
        self.search_gen += 1;
        self.searching = true;
        (v.searching, v.results, v.list) = (true, None, List::new(0));
        let (fs, tx, stop, n) = (self.fs.clone(), self.tx.clone(), self.search_stop.clone(), self.search_gen);
        let (mode, root, q) = (v.mode, v.root.clone(), v.query.as_str().trim().to_string());
        std::thread::spawn(move || {
            let named = |v: Vec<PathBuf>| v.into_iter().map(|path| Found { path, line: None }).collect();
            let found = match mode {
                Mode::Spotlight => fs
                    .spotlight(&q, &stop)
                    .map(|v| named(find::rank(v, &root, &crate::settings::expand("~"))))
                    .map_err(|e| format!("Spotlight: {e:#}")),
                Mode::Walk => Ok(named(fs.walk(&root, &q, &stop))),
                Mode::Contents => fs
                    .grep(&root, &q, &stop)
                    .map(|v| v.into_iter().map(|h| Found { path: h.path, line: Some((h.line, h.text)) }).collect())
                    .map_err(|e| format!("{e:#}")),
            };
            let _ = tx.send(Done::Found(n, found));
        });
    }

    /// Stops a running find; its results, if they come, are dropped.
    pub(crate) fn stop_search(&mut self) {
        self.search_stop.store(true, Ordering::Relaxed);
        self.search_gen += 1;
        self.searching = false;
    }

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
        self.raw.remove(&gone);
        let name = gone.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.status.info(format!("{name} is gone: showing its nearest parent"));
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

    /// `l`: into the highlighted folder; a symlink is followed to its target folder. An
    /// online-only folder is explained, not listed.
    fn enter(&mut self) {
        let Some(e) = self.selected().cloned() else { return };
        if !e.is_dir() {
            return;
        }
        if e.dataless {
            self.status.info(format!("{} is online only: Enter › Download fetches it", e.name));
            return;
        }
        let path = self.cwd.join(&e.name);
        let to = if e.link {
            match self.fs.resolve(&path) {
                Ok(t) => t,
                Err(err) => {
                    self.status.info(format!("{}: {err}", e.name));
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
        self.key(k);
        // A dialog just closed: a name clash still waiting shows now.
        self.ask_next();
        self.retarget();
    }

    /// A bracketed paste: one insert into the field being typed (a name, the filter, a find, a
    /// favorite), never keys, so a pasted line end doesn't submit it. Outside a field it does nothing.
    pub fn handle_paste(&mut self, text: &str) {
        let edit = match &mut self.overlay {
            Some(Overlay::Prompt(v)) => v.prompt.paste(text),
            Some(Overlay::Find(v)) if v.editing => v.query.paste(text),
            Some(Overlay::Settings(SettingsView { editing: Some(f), .. })) => f.paste(text),
            None if self.filtering => self.filter.paste(text),
            _ => return,
        };
        if self.overlay.is_none() && edit == Edit::Changed {
            self.refilter();
        }
    }

    /// A text field has focus: the terminal shows its bar cursor (`tui_story::Guard::typing`).
    pub fn typing(&self) -> bool {
        match &self.overlay {
            Some(Overlay::Prompt(_)) => true,
            Some(Overlay::Find(v)) => v.editing,
            Some(Overlay::Settings(v)) => v.editing.is_some(),
            Some(_) => false,
            None => self.filtering,
        }
    }

    fn key(&mut self, k: KeyEvent) {
        self.status.key();
        match self.overlay.take() {
            Some(Overlay::Conflict(v)) => return self.conflict_key(v, k),
            Some(Overlay::Confirm(v)) => return self.confirm_key(v, k),
            Some(Overlay::Prompt(v)) => return self.prompt_key(v, k),
            Some(Overlay::Menu(m)) => return self.menu_key(m, k),
            Some(Overlay::Help(h)) => return self.help_key(h, k),
            Some(Overlay::Jobs(l)) => return self.jobs_key(l, k),
            Some(Overlay::Settings(v)) => return self.settings_key(v, k),
            Some(Overlay::Find(v)) => return self.find_key(v, k),
            None => {}
        }
        if self.filtering {
            return self.filter_key(k);
        }
        match actions::action_of(k) {
            // Esc peels the filter first.
            Some(Action::Cancel) if !self.filter.is_empty() => self.clear_filter(),
            Some(Action::Favorite) => self.favorite(actions::favorite_of(k).unwrap_or(0)),
            Some(a) => self.run(a),
            None => {}
        }
    }

    /// `1`–`9`: to that favorite's folder. A missing or unset one does nothing.
    fn favorite(&mut self, n: usize) {
        if let Some(dir) = settings::resolve(self.fs.as_ref(), self.settings.favorite(n)) {
            self.visit(dir);
        }
    }

    fn help_key(&mut self, mut h: Help, k: KeyEvent) {
        match h.key(ACTIONS, k) {
            Some(Exit::Quit) => self.quit = true,
            Some(Exit::Close) => {}
            None => self.overlay = Some(Overlay::Help(h)),
        }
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
            Rename => self.rename_ask(None),
            NewFolder => self.new_item(true),
            NewFile => self.new_item(false),
            Trash => self.trash_ask(self.targets()),
            Edit => self.edit(None),
            Jobs => {
                let n = self.jobs.running().count();
                self.overlay = Some(Overlay::Jobs(List::new(n).closing(&[Universal::Parent])));
            }
            Info => {
                self.info = !self.info;
                self.request_preview();
            }
            Action::Filter => self.filtering = true,
            Action::Favorite => {} // needs its digit: `handle_key`
            Action::Settings => self.overlay = Some(Overlay::Settings(SettingsView::new())),
            Action::Sort => self.cycle_sort(),
            Action::Hidden => self.toggle_hidden(),
            ToggleKeys => {
                self.keybar.toggle();
                self.state.show_keys = self.keybar.shown();
                let _ = self.state.save_to(&self.state_path);
            }
            Help => self.overlay = Some(Overlay::Help(tui_story::help::Help::new(ACTIONS))),
            Refresh => self.refresh(),
            Find => self.open_find(Mode::Spotlight),
            SearchContents => self.open_find(Mode::Contents),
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

    fn jobs_key(&mut self, mut list: List, k: KeyEvent) {
        let ids: Vec<_> = self.jobs.running().map(|j| j.id).collect();
        list.set_len(ids.len());
        match list.key(ACTIONS, k, |_| true) {
            Step::Close | Step::Other(Action::Jobs) => return,
            Step::Quit => {
                self.quit = true;
                return;
            }
            Step::Pick(i) => {
                if let Some(id) = ids.get(i) {
                    self.jobs.cancel(*id);
                    self.status.info("Cancelling…");
                }
                return;
            }
            _ => {}
        }
        self.overlay = Some(Overlay::Jobs(list));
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
        match result {
            Ok(()) => self.status.info(done),
            Err(e) => self.status.error(format!("{name}: {e:#}")),
        }
    }
}

/// Results fetched off the UI thread, by path: those landed, those in flight, and those in flight
/// whose path changed meanwhile, dropped when they land.
struct Cache<T> {
    done: HashMap<PathBuf, T>,
    in_flight: HashSet<PathBuf>,
    stale: HashSet<PathBuf>,
}

impl<T> Default for Cache<T> {
    fn default() -> Self {
        Cache { done: HashMap::new(), in_flight: HashSet::new(), stale: HashSet::new() }
    }
}

impl<T> Cache<T> {
    fn get(&self, p: &Path) -> Option<&T> {
        self.done.get(p)
    }

    /// Whether to fetch `p`: neither landed nor in flight. It counts as in flight from here.
    fn start(&mut self, p: &Path) -> bool {
        !self.done.contains_key(p) && self.in_flight.insert(p.to_path_buf())
    }

    /// A fetch landed: kept, unless its path changed meanwhile (false: fetch it again).
    fn land(&mut self, p: PathBuf, v: T) -> bool {
        self.in_flight.remove(&p);
        if self.stale.remove(&p) {
            return false;
        }
        self.done.insert(p, v);
        true
    }

    /// Drops the landed result for `p`.
    fn forget(&mut self, p: &Path) {
        self.done.remove(p);
    }

    /// The paths `changed` picks changed: their landed results go, and those in flight are
    /// dropped when they land.
    fn drop_where(&mut self, changed: impl Fn(&Path) -> bool) {
        self.done.retain(|p, _| !changed(p));
        self.stale.extend(self.in_flight.iter().filter(|p| changed(p)).cloned());
    }
}
