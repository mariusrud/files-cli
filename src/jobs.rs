//! Background jobs: copies, moves and trashing. The app reaches them only
//! through `Jobs`: commands go over a channel to a dispatcher thread, which runs each job on its own
//! worker thread, and progress and results come back as `Event`s through the app's `Report` (the
//! app's one channel of finished background work), which the app hands to `Jobs::accept`. Nothing
//! here runs on the UI thread.
//!
//! A copy is written under a hidden temp name in the destination and renamed into place only once
//! complete, so a cancelled, failed or crashed copy never leaves a half-written item under the real
//! name. Each temp name is recorded in a per-run journal before it is created; the next start sweeps
//! what a dead run left behind (`sweep`). Adding a job kind means a `Job` variant and its arm in
//! `Worker::run`.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, Weak};

use crate::fs::{Fs, TEMP_MARK, is_temp};

pub type Id = u64;

/// A job to run.
#[derive(Debug, Clone)]
pub enum Job {
    /// Copies the items into `dest`. Into their own folder, a copy is named "name copy".
    Copy { items: Vec<PathBuf>, dest: PathBuf },
    /// Moves the items into `dest`: a rename on one volume, else a copy then a trash of the source.
    Move { items: Vec<PathBuf>, dest: PathBuf },
    /// Removes temp items a dead run left behind. Queued once, at start.
    Sweep,
    /// Puts text (`C`'s paths) on the macOS pasteboard, off the UI thread: `pbcopy` can wait.
    Pasteboard { text: String },
    /// Moves the items to the Trash (`D`), where Finder's Put Back works on them.
    Trash { items: Vec<PathBuf> },
}

impl Job {
    /// How the jobs list names it.
    pub fn label(&self) -> String {
        let (verb, items, dest) = match self {
            Job::Copy { items, dest } => ("Copy", items, dest),
            Job::Move { items, dest } => ("Move", items, dest),
            Job::Sweep => return "Clear leftover temp files".into(),
            Job::Pasteboard { .. } => return "Copy the path".into(),
            Job::Trash { items } => return format!("Move {} to the Trash", count_or_name(items)),
        };
        format!("{verb} {} to {}", count_or_name(items), name_of(dest))
    }

    /// Whether the jobs list shows it: housekeeping and quick jobs stay out of it.
    fn listed(&self) -> bool {
        matches!(self, Job::Copy { .. } | Job::Move { .. } | Job::Trash { .. })
    }
}

/// What a paste does with an item whose name is already taken in the destination.
///
/// Every name clash in a job, whether found before the copy starts or at the final rename (taken
/// while the copy ran), goes through `Worker::on_conflict`, which asks the job's `Ask`. The app's
/// `Ask` (`App::new`) sends the question to the app's conflict dialog and waits, on this job's
/// thread, for the person's choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    /// Both stay: the pasted item takes Finder's "name 2".
    KeepBoth,
    /// The taken item goes to the Trash once the pasted one is ready to take its place.
    Replace,
    Skip,
}

/// A choice, and whether it answers every later clash in the same job too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Answer {
    pub choice: Resolution,
    pub to_all: bool,
}

impl Answer {
    pub fn once(choice: Resolution) -> Answer {
        Answer { choice, to_all: false }
    }
}

/// Answers a name clash: the item being pasted and the path that is taken.
pub type Ask = Arc<dyn Fn(&Path, &Path) -> Answer + Send + Sync>;

/// A running job as the app shows it.
pub struct JobView {
    pub id: Id,
    pub label: String,
    /// The latest progress, e.g. "big.bin 45%"; empty until the first report.
    pub progress: String,
    listed: bool,
}

/// A finished job: what to tell the user and which folders to list afresh.
#[derive(Debug, Default)]
pub struct Outcome {
    pub message: Option<String>,
    pub touched: Vec<PathBuf>,
}

enum Cmd {
    Start(Id, Job),
    Cancel(Id),
}

/// What a job reports, from its own thread; the app passes each to `Jobs::accept`.
pub enum Event {
    Progress(Id, String),
    Done(Id, Outcome),
}

/// Where jobs send their events: the app wraps them into its own channel.
pub type Report = Arc<dyn Fn(Event) + Send + Sync>;

/// Skips every clash: for callers with no one to ask.
pub fn skip_all() -> Ask {
    Arc::new(|_: &Path, _: &Path| Answer::once(Resolution::Skip))
}

/// The app's handle on the jobs.
pub struct Jobs {
    tx: Sender<Cmd>,
    next: Id,
    running: Vec<JobView>,
}

impl Jobs {
    /// Starts the dispatcher; the first job it runs sweeps what earlier runs left in `journal_dir`.
    /// `ask` answers every name clash (see `Resolution`); `report` carries every event.
    pub fn new(fs: Arc<dyn Fs>, journal_dir: PathBuf, ask: Ask, report: Report) -> Jobs {
        let (tx, cmds) = channel();
        std::thread::spawn(move || dispatch(fs, journal_dir, ask, cmds, report));
        let mut jobs = Jobs { tx, next: 1, running: vec![] };
        jobs.start(Job::Sweep);
        jobs
    }

    pub fn start(&mut self, job: Job) -> Id {
        let id = self.next;
        self.next += 1;
        self.running.push(JobView { id, label: job.label(), progress: String::new(), listed: job.listed() });
        let _ = self.tx.send(Cmd::Start(id, job));
        id
    }

    /// Asks a job to stop. It cleans up its temp item and reports as cancelled.
    pub fn cancel(&self, id: Id) {
        let _ = self.tx.send(Cmd::Cancel(id));
    }

    /// Running jobs, oldest first, without the unlisted ones (the start-up sweep, the pasteboard).
    pub fn running(&self) -> impl Iterator<Item = &JobView> {
        self.running.iter().filter(|j| j.listed)
    }

    /// Whether no job is running, unlisted ones included.
    pub fn idle(&self) -> bool {
        self.running.is_empty()
    }

    /// Takes in one event; a finished job's outcome comes back.
    pub fn accept(&mut self, e: Event) -> Option<Outcome> {
        match e {
            Event::Progress(id, p) => {
                if let Some(j) = self.running.iter_mut().find(|j| j.id == id) {
                    j.progress = p;
                }
                None
            }
            Event::Done(id, o) => {
                self.running.retain(|j| j.id != id);
                Some(o)
            }
        }
    }
}

fn dispatch(fs: Arc<dyn Fs>, journal_dir: PathBuf, ask: Ask, cmds: Receiver<Cmd>, report: Report) {
    let journal = Arc::new(Journal::open(journal_dir));
    let mut flags: HashMap<Id, Weak<AtomicBool>> = HashMap::new();
    for cmd in cmds {
        flags.retain(|_, f| f.strong_count() > 0);
        match cmd {
            Cmd::Start(id, job) => {
                let cancel = Arc::new(AtomicBool::new(false));
                flags.insert(id, Arc::downgrade(&cancel));
                let w = Worker {
                    id,
                    fs: fs.clone(),
                    journal: journal.clone(),
                    ask: ask.clone(),
                    to_all: Cell::new(None),
                    cancel,
                    report: report.clone(),
                };
                std::thread::spawn(move || {
                    let o = w.run(job);
                    (w.report)(Event::Done(id, o));
                });
            }
            Cmd::Cancel(id) => {
                if let Some(f) = flags.get(&id).and_then(Weak::upgrade) {
                    f.store(true, Ordering::SeqCst);
                }
            }
        }
    }
}

struct Worker {
    id: Id,
    fs: Arc<dyn Fs>,
    journal: Arc<Journal>,
    ask: Ask,
    /// An answer given "to all": every later clash in this job takes it without asking.
    to_all: Cell<Option<Resolution>>,
    cancel: Arc<AtomicBool>,
    report: Report,
}

/// One item's result within a paste.
enum Did {
    Done,
    Skipped,
    Cancelled,
}

impl Worker {
    fn run(&self, job: Job) -> Outcome {
        match job {
            Job::Copy { items, dest } => self.paste(&items, &dest, false),
            Job::Move { items, dest } => self.paste(&items, &dest, true),
            Job::Sweep => self.journal.sweep(&*self.fs),
            // Success keeps the "Copied …" the app showed at once; only a failure says more.
            Job::Pasteboard { text } => Outcome {
                message: self.fs.set_pasteboard(&text).err().map(|e| format!("Couldn't copy the path: {e:#}")),
                touched: vec![],
            },
            Job::Trash { items } => self.trash(&items),
        }
    }

    fn trash(&self, items: &[PathBuf]) -> Outcome {
        let touched: BTreeSet<PathBuf> = items.iter().filter_map(|p| p.parent()).map(Path::to_path_buf).collect();
        let message = match self.fs.trash(items) {
            Ok(()) => format!("Moved {} to the Trash", count_or_name(items)),
            Err(e) => format!("Couldn't move {} to the Trash: {e:#}", count_or_name(items)),
        };
        Outcome { message: Some(message), touched: touched.into_iter().collect() }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// The one place a name clash is answered (see `Resolution`).
    fn on_conflict(&self, item: &Path, taken: &Path) -> Resolution {
        if let Some(r) = self.to_all.get() {
            return r;
        }
        let a = (self.ask)(item, taken);
        if a.to_all {
            self.to_all.set(Some(a.choice));
        }
        a.choice
    }

    /// Renames `from` (the item itself, or its finished copy under a temp name) to `target`. A
    /// name taken by then goes to `on_conflict`; `replace` trashes what holds it first.
    fn place(&self, item: &Path, from: &Path, target: &Path, mut replace: bool) -> anyhow::Result<Did> {
        let mut target = target.to_path_buf();
        loop {
            if replace && self.fs.stat(&target).is_some() {
                if item.starts_with(&target) {
                    anyhow::bail!("can't replace {}: it holds the item", name_of(&target));
                }
                self.fs.trash(std::slice::from_ref(&target))?;
            }
            match self.fs.rename(from, &target) {
                Ok(()) => return Ok(Did::Done),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => match self.on_conflict(item, &target) {
                    Resolution::Skip => return Ok(Did::Skipped),
                    Resolution::Replace => replace = true,
                    Resolution::KeepBoth => {
                        target = self.keep_both_name(item, &target);
                        replace = false;
                    }
                },
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn paste(&self, items: &[PathBuf], dest: &Path, moving: bool) -> Outcome {
        let (verb, past) = if moving { ("move", "Moved") } else { ("copy", "Copied") };
        let (mut done, mut skipped, mut errors) = (0, vec![], vec![]);
        let mut touched: BTreeSet<PathBuf> = [dest.to_path_buf()].into();
        for item in items {
            if self.cancelled() {
                break;
            }
            let Some(name) = item.file_name() else { continue };
            let home = item.parent().is_some_and(|p| p == dest);
            if moving && home {
                continue; // already here
            }
            let mut target = if home { self.duplicate_name(item) } else { dest.join(name) };
            let mut replace = false;
            if self.fs.stat(&target).is_some() {
                match self.on_conflict(item, &target) {
                    Resolution::Skip => {
                        skipped.push(name_of(item));
                        continue;
                    }
                    Resolution::KeepBoth => target = self.keep_both_name(item, &target),
                    Resolution::Replace => replace = true,
                }
            }
            if let Some(p) = item.parent() {
                touched.insert(p.to_path_buf());
            }
            let result =
                if moving { self.move_one(item, &target, replace) } else { self.copy_one(item, &target, replace) };
            match result {
                Ok(Did::Done) => done += 1,
                Ok(Did::Skipped) => skipped.push(name_of(item)),
                Ok(Did::Cancelled) => break,
                Err(e) => errors.push(format!("{}: {e:#}", name_of(item))),
            }
        }
        let mut msg = if self.cancelled() {
            format!("Cancelled the {verb}; {done} of {} done", items.len())
        } else {
            format!("{past} {} to {}", count(done), name_of(dest))
        };
        if !skipped.is_empty() {
            msg += &format!("; skipped {} (name taken)", skipped.join(", "));
        }
        if !errors.is_empty() {
            msg += &format!("; failed: {}", errors.join("; "));
        }
        Outcome { message: Some(msg), touched: touched.into_iter().collect() }
    }

    /// Finder's Duplicate naming: "name copy", then "name copy 2", "name copy 3"…
    fn duplicate_name(&self, item: &Path) -> PathBuf {
        let dir = item.parent().unwrap_or(Path::new("/"));
        let is_dir = self.fs.stat(item).is_some_and(|e| e.is_dir());
        let name = name_of(item);
        let (stem, ext) = match (is_dir, item.file_stem(), item.extension()) {
            (false, Some(s), Some(e)) => (s.to_string_lossy().into_owned(), format!(".{}", e.to_string_lossy())),
            _ => (name, String::new()),
        };
        (1..)
            .map(|n| if n == 1 { format!("{stem} copy{ext}") } else { format!("{stem} copy {n}{ext}") })
            .map(|n| dir.join(n))
            .find(|p| self.fs.stat(p).is_none())
            .expect("some name is free")
    }

    /// Keep both's name for `item` beside the taken `target`: Finder's "name 2", "name 3"…
    fn keep_both_name(&self, item: &Path, target: &Path) -> PathBuf {
        let is_dir = self.fs.stat(item).is_some_and(|e| e.is_dir() && !e.link);
        numbered(&*self.fs, target, is_dir)
    }

    /// Same volume: a rename, so nothing is read (a cloud placeholder stays one). Across volumes:
    /// a copy, and only once it is complete, the source to the Trash.
    fn move_one(&self, item: &Path, target: &Path, replace: bool) -> anyhow::Result<Did> {
        let dest = target.parent().unwrap_or(Path::new("/"));
        if self.fs.volume(item)? == self.fs.volume(dest)? {
            return self.place(item, item, target, replace);
        }
        let did = self.copy_one(item, target, replace)?;
        if matches!(did, Did::Done) {
            self.fs.trash(&[item.to_path_buf()])?;
        }
        Ok(did)
    }

    /// Copies under a temp name beside the target, then renames it into place (`place`: a
    /// Replace trashes the old item only now, once the copy is complete).
    fn copy_one(&self, item: &Path, target: &Path, replace: bool) -> anyhow::Result<Did> {
        let dest = target.parent().unwrap_or(Path::new("/"));
        let temp = self.journal.temp_in(dest, self.id);
        let result = self.copy_tree(item, &temp);
        let did = match result {
            Ok(()) if !self.cancelled() => self.place(item, &temp, target, replace),
            Ok(()) => Ok(Did::Cancelled),
            Err(_) if self.cancelled() => Ok(Did::Cancelled),
            Err(e) => Err(e.into()),
        };
        if !matches!(did, Ok(Did::Done)) {
            let _ = self.fs.remove_temp(&temp);
        }
        self.journal.forget(&temp);
        did
    }

    /// A folder is recreated and its contents copied; anything else (a symlink included) is
    /// copied as itself.
    fn copy_tree(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        if self.cancelled() {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let at = self.fs.stat(from);
        let real_dir = at.as_ref().is_some_and(|e| e.is_dir() && !e.link);
        if !real_dir {
            let name = name_of(from);
            // A cloud placeholder: reading it would fail (`fs::guard_io`), so it downloads first,
            // as Finder's copy does (ADR 2026-12-07_cloud-placeholders-never-read).
            if at.is_some_and(|e| e.dataless && !e.link) {
                (self.report)(Event::Progress(self.id, format!("{name} downloading")));
                self.fs.download(from).map_err(std::io::Error::other)?;
            }
            let mut shown = u64::MAX;
            return self.fs.copy_file(from, to, &mut |done, total| {
                let pct = (done * 100).checked_div(total).unwrap_or(100);
                if pct != shown {
                    shown = pct;
                    (self.report)(Event::Progress(self.id, format!("{name} {pct}%")));
                }
                !self.cancelled()
            });
        }
        self.fs.create_dir(to)?;
        let entries = self.fs.list(from).map_err(|e| std::io::Error::other(format!("{e:?}")))?;
        for e in entries {
            self.copy_tree(&from.join(&e.name), &to.join(&e.name))?;
        }
        Ok(())
    }
}

/// The temp names this run has written and not yet renamed or removed, one file per run in the
/// journal folder, named by the process id. A file whose process has died, or one carrying this
/// process's own id (an earlier run that died, since this one has just started), is swept.
struct Journal {
    dir: PathBuf,
    file: PathBuf,
    names: Mutex<BTreeSet<PathBuf>>,
    counter: Mutex<u64>,
}

impl Journal {
    fn open(dir: PathBuf) -> Journal {
        let file = dir.join(std::process::id().to_string());
        Journal { dir, file, names: Mutex::default(), counter: Mutex::default() }
    }

    /// A fresh temp name in `dest`, recorded before anything is written under it.
    fn temp_in(&self, dest: &Path, job: Id) -> PathBuf {
        let n = {
            let mut c = self.counter.lock().unwrap();
            *c += 1;
            *c
        };
        let temp = dest.join(format!("{TEMP_MARK}{}-{job}-{n}", std::process::id()));
        let mut names = self.names.lock().unwrap();
        names.insert(temp.clone());
        self.save(&names);
        temp
    }

    fn forget(&self, temp: &Path) {
        let mut names = self.names.lock().unwrap();
        names.remove(temp);
        self.save(&names);
    }

    fn save(&self, names: &BTreeSet<PathBuf>) {
        if names.is_empty() {
            let _ = std::fs::remove_file(&self.file);
            return;
        }
        let _ = std::fs::create_dir_all(&self.dir);
        let text: String = names.iter().map(|p| format!("{}\n", p.display())).collect();
        let _ = std::fs::write(&self.file, text);
    }

    /// Removes the temp items dead runs left, and their journals.
    fn sweep(&self, fs: &dyn Fs) -> Outcome {
        let mut removed = 0;
        let mut touched = vec![];
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return Outcome::default() };
        for f in rd.flatten() {
            let Some(pid) = f.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
            if pid != std::process::id() as i32 && alive(pid) {
                continue;
            }
            for line in std::fs::read_to_string(f.path()).unwrap_or_default().lines() {
                let p = PathBuf::from(line);
                if is_temp(&p) && fs.stat(&p).is_some() && fs.remove_temp(&p).is_ok() {
                    removed += 1;
                    touched.extend(p.parent().map(Path::to_path_buf));
                }
            }
            let _ = std::fs::remove_file(f.path());
        }
        let message = (removed > 0).then(|| format!("Cleared {} left by an interrupted copy", count(removed)));
        Outcome { message, touched }
    }
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    unsafe { libc::kill(pid, 0) == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM) }
}

/// `target` numbered as Finder's Keep both does: "name 2", "name 3"…, a file's number before its
/// extension. The first name nothing holds.
pub fn numbered(fs: &dyn Fs, target: &Path, is_dir: bool) -> PathBuf {
    let dir = target.parent().unwrap_or(Path::new("/"));
    let (stem, ext) = match (is_dir, target.file_stem(), target.extension()) {
        (false, Some(s), Some(e)) => (s.to_string_lossy().into_owned(), format!(".{}", e.to_string_lossy())),
        _ => (name_of(target), String::new()),
    };
    (2..).map(|n| dir.join(format!("{stem} {n}{ext}"))).find(|p| fs.stat(p).is_none()).expect("some name is free")
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

fn count(n: usize) -> String {
    if n == 1 { "1 item".into() } else { format!("{n} items") }
}

fn count_or_name(items: &[PathBuf]) -> String {
    match items {
        [one] => name_of(one),
        _ => count(items.len()),
    }
}
